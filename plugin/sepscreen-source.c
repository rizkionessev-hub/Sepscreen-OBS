/*
 * SepScreen untuk OBS: source "SepScreen (HP Android)".
 * Cukup Add Source -> isi IP HP. Tidak ada jendela lain, tidak butuh internet (hanya LAN / hotspot).
 * Semua kerja berat (ADB, server scrcpy, decode H.264) ada di inti Rust (core/), lihat sepscreen_core.h.
 */
#include <obs-module.h>
#include <util/platform.h>
#include <string.h>
#include <stdio.h>
#include "sepscreen_core.h"

OBS_DECLARE_MODULE()

MODULE_EXPORT const char *obs_module_description(void)
{
	return "SepScreen: mirror layar HP Android ke OBS lewat ADB (IP/WiFi atau USB), tanpa internet.";
}

MODULE_EXPORT const char *obs_module_name(void)
{
	return "SepScreen";
}

#define S_ADDRESS "address"
#define S_SIZE "max_size"
#define S_FPS "fps"
#define S_BITRATE "bitrate_mbps"
#define S_AUDIO "audio"
#define S_LOWLAT "low_latency"
#define S_PAIR_ADDR "pair_addr"
#define S_PAIR_CODE "pair_code"

struct sep_src {
	obs_source_t *source;
	sep_client *client;
	/* konfigurasi yang sedang berjalan, untuk deteksi perubahan */
	char address[160];
	uint32_t max_size, fps, bitrate;
	bool audio;
	/* hasil tombol terakhir (Pair / port tetap) */
	char action_msg[320];
};

/* ---- callback dari thread latar inti Rust (dijamin tidak dipanggil lagi setelah sep_stop) ---- */

static void on_video(void *user, const uint8_t *rgba, uint32_t w, uint32_t h)
{
	struct sep_src *s = user;
	struct obs_source_frame f;
	memset(&f, 0, sizeof(f));
	f.data[0] = (uint8_t *)rgba;
	f.linesize[0] = w * 4;
	f.width = w;
	f.height = h;
	f.format = VIDEO_FORMAT_RGBA;
	f.full_range = true;
	f.timestamp = os_gettime_ns();
	obs_source_output_video(s->source, &f); /* OBS menyalin datanya */
}

static void on_audio(void *user, const uint8_t *pcm, uint32_t frames)
{
	struct sep_src *s = user;
	struct obs_source_audio a;
	memset(&a, 0, sizeof(a));
	a.data[0] = pcm;
	a.frames = frames;
	a.speakers = SPEAKERS_STEREO;
	a.format = AUDIO_FORMAT_16BIT;
	a.samples_per_sec = 48000;
	a.timestamp = os_gettime_ns();
	obs_source_output_audio(s->source, &a);
}

static void on_log(void *user, int level, const char *msg)
{
	struct sep_src *s = user;
	blog(level == 2 ? LOG_WARNING : LOG_INFO, "[sepscreen] '%s': %s", obs_source_get_name(s->source), msg);
}

/* ---- siklus hidup source ---- */

static void restart_client(struct sep_src *s, obs_data_t *settings)
{
	const char *addr = obs_data_get_string(settings, S_ADDRESS);
	uint32_t size = (uint32_t)obs_data_get_int(settings, S_SIZE);
	uint32_t fps = (uint32_t)obs_data_get_int(settings, S_FPS);
	uint32_t br = (uint32_t)obs_data_get_int(settings, S_BITRATE);
	bool audio = obs_data_get_bool(settings, S_AUDIO);

	bool same = s->client && strcmp(addr, s->address) == 0 && size == s->max_size && fps == s->fps &&
		    br == s->bitrate && audio == s->audio;
	if (same)
		return;

	if (s->client) {
		sep_stop(s->client);
		s->client = NULL;
	}
	snprintf(s->address, sizeof(s->address), "%s", addr);
	s->max_size = size;
	s->fps = fps;
	s->bitrate = br;
	s->audio = audio;

	sep_config cfg = {s->address, size, fps, br, audio ? 1 : 0};
	s->client = sep_start(&cfg, on_video, on_audio, on_log, s);
}

static const char *sep_get_name(void *unused)
{
	(void)unused;
	return "SepScreen (HP Android)";
}

static void sep_update(void *data, obs_data_t *settings)
{
	struct sep_src *s = data;
	obs_source_set_async_unbuffered(s->source, obs_data_get_bool(settings, S_LOWLAT));
	restart_client(s, settings);
}

static void *sep_create(obs_data_t *settings, obs_source_t *source)
{
	struct sep_src *s = bzalloc(sizeof(*s));
	s->source = source;
	sep_update(s, settings);
	return s;
}

static void sep_destroy(void *data)
{
	struct sep_src *s = data;
	if (s->client)
		sep_stop(s->client);
	bfree(s);
}

static void sep_defaults(obs_data_t *settings)
{
	obs_data_set_default_string(settings, S_ADDRESS, "");
	obs_data_set_default_int(settings, S_SIZE, 1024);
	obs_data_set_default_int(settings, S_FPS, 30);
	obs_data_set_default_int(settings, S_BITRATE, 6);
	obs_data_set_default_bool(settings, S_AUDIO, true);
	obs_data_set_default_bool(settings, S_LOWLAT, true);
}

/* ---- tombol di properti ---- */

static bool btn_refresh(obs_properties_t *props, obs_property_t *prop, void *data)
{
	(void)props;
	(void)prop;
	(void)data;
	return true; /* bangun ulang properti -> status terbaru */
}

static bool btn_reconnect(obs_properties_t *props, obs_property_t *prop, void *data)
{
	struct sep_src *s = data;
	(void)props;
	(void)prop;
	obs_data_t *settings = obs_source_get_settings(s->source);
	if (s->client) {
		sep_stop(s->client);
		s->client = NULL;
	}
	s->address[0] = '\0';
	s->max_size = 0; /* paksa dianggap berubah */
	restart_client(s, settings);
	obs_data_release(settings);
	snprintf(s->action_msg, sizeof(s->action_msg), "Menyambung ulang...");
	return true;
}

static bool btn_pair(obs_properties_t *props, obs_property_t *prop, void *data)
{
	struct sep_src *s = data;
	(void)props;
	(void)prop;
	obs_data_t *settings = obs_source_get_settings(s->source);
	char out[300] = {0};
	int rc = sep_pair(obs_data_get_string(settings, S_PAIR_ADDR), obs_data_get_string(settings, S_PAIR_CODE), out,
			  sizeof(out));
	obs_data_release(settings);
	snprintf(s->action_msg, sizeof(s->action_msg), "%s%s", rc == 0 ? "Pairing berhasil. " : "Pairing: ", out);
	if (rc == 0)
		strncat(s->action_msg, " Sekarang isi 'Alamat HP' dengan IP:port dari layar Debugging nirkabel.",
			sizeof(s->action_msg) - strlen(s->action_msg) - 1);
	return true;
}

static bool btn_tcpip(obs_properties_t *props, obs_property_t *prop, void *data)
{
	struct sep_src *s = data;
	(void)props;
	(void)prop;
	char out[300] = {0};
	int rc = sep_enable_tcpip(out, sizeof(out));
	if (rc == 0) {
		obs_data_t *settings = obs_source_get_settings(s->source);
		obs_data_set_string(settings, S_ADDRESS, out);
		obs_source_update(s->source, settings);
		obs_data_release(settings);
		snprintf(s->action_msg, sizeof(s->action_msg),
			 "Port tetap aktif. Alamat HP diisi %s. Kabel USB boleh dicabut.", out);
	} else {
		snprintf(s->action_msg, sizeof(s->action_msg), "%s", out);
	}
	return true;
}

static obs_properties_t *sep_properties(void *data)
{
	struct sep_src *s = data;
	obs_properties_t *p = obs_properties_create();
	obs_property_t *o;

	/* status */
	char st[400] = {0};
	int lv = sep_status(s->client, st, sizeof(st));
	char info[760];
	if (s->action_msg[0])
		snprintf(info, sizeof(info), "%s\n\nStatus: %s", s->action_msg, st);
	else
		snprintf(info, sizeof(info), "Status: %s", st);
	o = obs_properties_add_text(p, "status_info", info, OBS_TEXT_INFO);
	obs_property_text_set_info_word_wrap(o, true);
	obs_property_text_set_info_type(o, lv == 2 ? OBS_TEXT_INFO_ERROR : OBS_TEXT_INFO_NORMAL);
	obs_properties_add_button(p, "btn_refresh", "Segarkan status", btn_refresh);

	/* koneksi */
	o = obs_properties_add_text(p, S_ADDRESS, "Alamat HP (IP atau IP:port)", OBS_TEXT_DEFAULT);
	obs_property_set_long_description(
		o, "Contoh 192.168.1.20 (port 5555) atau 192.168.1.20:37215 (port dari layar Debugging nirkabel). "
		   "Kosongkan untuk memakai HP yang dicolok USB / terdeteksi otomatis.");
	obs_properties_add_button(p, "btn_reconnect", "Sambung ulang", btn_reconnect);

	/* mode IP-saja: sekali colok USB */
	obs_properties_add_button(p, "btn_tcpip", "Colok USB sekali: aktifkan port tetap 5555 + isi IP otomatis",
				  btn_tcpip);

	/* pairing Android 11+ */
	obs_properties_t *g = obs_properties_create();
	obs_properties_add_text(g, S_PAIR_ADDR, "IP:port pairing", OBS_TEXT_DEFAULT);
	obs_properties_add_text(g, S_PAIR_CODE, "Kode 6 digit", OBS_TEXT_DEFAULT);
	obs_properties_add_button(g, "btn_pair", "Pair", btn_pair);
	obs_properties_add_group(p, "grp_pair", "Pairing debugging nirkabel (Android 11+, sekali saja)",
				 OBS_GROUP_NORMAL, g);

	/* kualitas */
	o = obs_properties_add_list(p, S_SIZE, "Resolusi", OBS_COMBO_TYPE_LIST, OBS_COMBO_FORMAT_INT);
	obs_property_list_add_int(o, "480p", 480);
	obs_property_list_add_int(o, "720p", 720);
	obs_property_list_add_int(o, "1024p", 1024);
	obs_property_list_add_int(o, "1280p", 1280);
	obs_property_list_add_int(o, "1600p", 1600);
	obs_property_list_add_int(o, "1920p", 1920);
	obs_property_list_add_int(o, "Asli HP", 0);

	o = obs_properties_add_list(p, S_FPS, "FPS", OBS_COMBO_TYPE_LIST, OBS_COMBO_FORMAT_INT);
	static const int fps[] = {15, 24, 30, 45, 60};
	for (size_t i = 0; i < sizeof(fps) / sizeof(fps[0]); i++) {
		char t[16];
		snprintf(t, sizeof(t), "%d", fps[i]);
		obs_property_list_add_int(o, t, fps[i]);
	}

	o = obs_properties_add_list(p, S_BITRATE, "Bitrate", OBS_COMBO_TYPE_LIST, OBS_COMBO_FORMAT_INT);
	static const int br[] = {1, 2, 3, 4, 6, 8, 12, 16, 20};
	for (size_t i = 0; i < sizeof(br) / sizeof(br[0]); i++) {
		char t[16];
		snprintf(t, sizeof(t), "%d Mbps", br[i]);
		obs_property_list_add_int(o, t, br[i]);
	}

	obs_properties_add_bool(p, S_AUDIO, "Suara HP (Android 11+)");
	obs_properties_add_bool(p, S_LOWLAT, "Latensi rendah (tanpa buffer OBS)");
	return p;
}

static struct obs_source_info sep_info = {
	.id = "sepscreen_source",
	.type = OBS_SOURCE_TYPE_INPUT,
	.output_flags = OBS_SOURCE_ASYNC_VIDEO | OBS_SOURCE_AUDIO | OBS_SOURCE_DO_NOT_DUPLICATE,
	.get_name = sep_get_name,
	.create = sep_create,
	.destroy = sep_destroy,
	.update = sep_update,
	.get_defaults = sep_defaults,
	.get_properties = sep_properties,
	.icon_type = OBS_ICON_TYPE_CAMERA,
};

bool obs_module_load(void)
{
#ifdef _WIN32
	char *adb = obs_module_file("adb/adb.exe");
#else
	char *adb = obs_module_file("adb/adb");
#endif
	if (adb) {
		sep_set_adb_path(adb);
		bfree(adb);
	} else {
		blog(LOG_WARNING, "[sepscreen] folder adb tidak ditemukan di data plugin; memakai adb dari PATH");
	}
	obs_register_source(&sep_info);
	blog(LOG_INFO, "[sepscreen] dimuat");
	return true;
}
