/*
 * clipwright_media: a small C interface over FFmpeg's libav* libraries.
 *
 * It provides two things the editor needs from media files:
 *   - probing: duration, frame size, frame rate and stream presence
 *   - frame decoding: the video frame at a given time, scaled to RGBA
 *
 * All functions are reentrant for separate decoder handles. A single
 * handle must not be used from two threads at once.
 */
#ifndef CLIPWRIGHT_MEDIA_H
#define CLIPWRIGHT_MEDIA_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define CW_OK 0
#define CW_ERR_OPEN -1
#define CW_ERR_NO_VIDEO -2
#define CW_ERR_DECODE -3
#define CW_ERR_ARG -4

typedef struct cw_info {
    double duration;    /* seconds; 0 when the container does not say */
    int32_t width;      /* pixels of the first video stream */
    int32_t height;
    double fps;         /* average frame rate; 0 when unknown */
    int32_t has_video;
    int32_t has_audio;
} cw_info;

typedef struct cw_decoder cw_decoder;

/* Reads container and stream metadata. Returns CW_OK or a CW_ERR_* code. */
int cw_probe(const char *path, cw_info *info);

/* Opens a decoder for the first video stream. Returns NULL on failure. */
cw_decoder *cw_decoder_open(const char *path);

/* Frees a decoder. Safe to call with NULL. */
void cw_decoder_close(cw_decoder *dec);

/*
 * Writes the frame shown at time t (seconds) into `rgba`, which must hold
 * out_w * out_h * 4 bytes. The frame is scaled to out_w x out_h.
 * Seeks when t moves backwards or jumps far ahead; otherwise decodes forward,
 * so sequential playback is cheap.
 */
int cw_decoder_frame_at(cw_decoder *dec, double t, uint8_t *rgba,
                        int32_t out_w, int32_t out_h);

#ifdef __cplusplus
}
#endif

#endif /* CLIPWRIGHT_MEDIA_H */
