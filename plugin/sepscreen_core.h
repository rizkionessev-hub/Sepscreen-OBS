/* API C inti Rust (core/src/lib.rs). Jaga agar tetap sinkron dengan lib.rs. */
#pragma once
#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct sep_client sep_client;

typedef struct {
	const char *address; /* "" = otomatis (USB / mDNS) */
	uint32_t max_size;   /* sisi terpanjang, 0 = ukuran asli */
	uint32_t fps;
	uint32_t bitrate_mbps;
	int32_t audio;
} sep_config;

typedef void (*sep_video_cb)(void *user, const uint8_t *rgba, uint32_t w, uint32_t h);
typedef void (*sep_audio_cb)(void *user, const uint8_t *pcm_s16le_stereo_48k, uint32_t frames);
typedef void (*sep_log_cb)(void *user, int level, const char *msg); /* 0 menyambung, 1 tersambung, 2 galat */

void sep_set_adb_path(const char *path);
sep_client *sep_start(const sep_config *cfg, sep_video_cb video, sep_audio_cb audio, sep_log_cb log, void *user);
void sep_stop(sep_client *c);
int sep_status(const sep_client *c, char *out, size_t len);
int sep_pair(const char *addr, const char *code, char *out, size_t len);
int sep_enable_tcpip(char *out, size_t len);

#ifdef __cplusplus
}
#endif
