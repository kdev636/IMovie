#include "clipwright_media.h"

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/avutil.h>
#include <libavutil/imgutils.h>
#include <libswscale/swscale.h>

#include <math.h>
#include <stdlib.h>

/* If the decoder is more than this far ahead of the request, seek instead of decoding forward. */
#define CW_SEEK_AHEAD_SECONDS 2.0

struct cw_decoder {
    AVFormatContext *fmt;
    AVCodecContext *vctx;
    AVStream *vstream;
    int vidx;

    AVPacket *pkt;
    AVFrame *scratch;   /* frame being received from the codec */
    AVFrame *current;   /* last frame whose time is <= the requested time */
    AVFrame *pending;   /* next frame, not yet shown */
    int have_current;
    int have_pending;
    int draining;       /* input has ended; only codec flush remains */
    int at_end;         /* codec has no more frames */
    double pending_time;
    double current_time;

    struct SwsContext *sws;
};

static double frame_time(const AVFrame *f, const AVStream *st) {
    int64_t pts = f->best_effort_timestamp;
    if (pts == AV_NOPTS_VALUE) {
        return -1.0;
    }
    return (double)pts * av_q2d(st->time_base);
}

int cw_probe(const char *path, cw_info *info) {
    if (!path || !info) {
        return CW_ERR_ARG;
    }
    AVFormatContext *fmt = NULL;
    info->duration = 0.0;
    info->width = 0;
    info->height = 0;
    info->fps = 0.0;
    info->has_video = 0;
    info->has_audio = 0;

    if (avformat_open_input(&fmt, path, NULL, NULL) < 0) {
        return CW_ERR_OPEN;
    }
    if (avformat_find_stream_info(fmt, NULL) < 0) {
        avformat_close_input(&fmt);
        return CW_ERR_OPEN;
    }

    if (fmt->duration != AV_NOPTS_VALUE && fmt->duration > 0) {
        info->duration = (double)fmt->duration / AV_TIME_BASE;
    }

    int vidx = av_find_best_stream(fmt, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    if (vidx >= 0) {
        AVStream *st = fmt->streams[vidx];
        info->has_video = 1;
        info->width = st->codecpar->width;
        info->height = st->codecpar->height;
        if (st->avg_frame_rate.num > 0 && st->avg_frame_rate.den > 0) {
            info->fps = av_q2d(st->avg_frame_rate);
        } else if (st->r_frame_rate.num > 0 && st->r_frame_rate.den > 0) {
            info->fps = av_q2d(st->r_frame_rate);
        }
        /* Some containers report duration only on the stream. */
        if (info->duration <= 0.0 && st->duration != AV_NOPTS_VALUE) {
            info->duration = st->duration * av_q2d(st->time_base);
        }
    }
    if (av_find_best_stream(fmt, AVMEDIA_TYPE_AUDIO, -1, -1, NULL, 0) >= 0) {
        info->has_audio = 1;
    }

    avformat_close_input(&fmt);
    return CW_OK;
}

static void decoder_free_frames(cw_decoder *d) {
    av_frame_free(&d->scratch);
    av_frame_free(&d->current);
    av_frame_free(&d->pending);
    av_packet_free(&d->pkt);
    sws_freeContext(d->sws);
}

void cw_decoder_close(cw_decoder *d) {
    if (!d) {
        return;
    }
    decoder_free_frames(d);
    avcodec_free_context(&d->vctx);
    avformat_close_input(&d->fmt);
    free(d);
}

cw_decoder *cw_decoder_open(const char *path) {
    if (!path) {
        return NULL;
    }
    cw_decoder *d = calloc(1, sizeof(*d));
    if (!d) {
        return NULL;
    }
    d->vidx = -1;

    if (avformat_open_input(&d->fmt, path, NULL, NULL) < 0) {
        goto fail;
    }
    if (avformat_find_stream_info(d->fmt, NULL) < 0) {
        goto fail;
    }
    d->vidx = av_find_best_stream(d->fmt, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
    if (d->vidx < 0) {
        goto fail;
    }
    d->vstream = d->fmt->streams[d->vidx];

    const AVCodec *codec = avcodec_find_decoder(d->vstream->codecpar->codec_id);
    if (!codec) {
        goto fail;
    }
    d->vctx = avcodec_alloc_context3(codec);
    if (!d->vctx) {
        goto fail;
    }
    if (avcodec_parameters_to_context(d->vctx, d->vstream->codecpar) < 0) {
        goto fail;
    }
    if (avcodec_open2(d->vctx, codec, NULL) < 0) {
        goto fail;
    }

    d->pkt = av_packet_alloc();
    d->scratch = av_frame_alloc();
    d->current = av_frame_alloc();
    d->pending = av_frame_alloc();
    if (!d->pkt || !d->scratch || !d->current || !d->pending) {
        goto fail;
    }
    return d;

fail:
    cw_decoder_close(d);
    return NULL;
}

/* Receives the next decoded video frame into `out`. Returns 0, or -1 at end of stream. */
static int next_video_frame(cw_decoder *d, AVFrame *out) {
    for (;;) {
        int ret = avcodec_receive_frame(d->vctx, d->scratch);
        if (ret == 0) {
            av_frame_unref(out);
            av_frame_move_ref(out, d->scratch);
            return 0;
        }
        if (ret == AVERROR_EOF) {
            d->at_end = 1;
            return -1;
        }
        if (ret != AVERROR(EAGAIN)) {
            return -1;
        }
        if (d->draining) {
            /* The codec should have returned EOF once drained; treat anything else as the end. */
            d->at_end = 1;
            return -1;
        }
        ret = av_read_frame(d->fmt, d->pkt);
        if (ret < 0) {
            avcodec_send_packet(d->vctx, NULL);
            d->draining = 1;
            continue;
        }
        if (d->pkt->stream_index == d->vidx) {
            avcodec_send_packet(d->vctx, d->pkt);
        }
        av_packet_unref(d->pkt);
    }
}

static void reset_position(cw_decoder *d, double t) {
    int64_t ts = (int64_t)llround(t / av_q2d(d->vstream->time_base));
    av_seek_frame(d->fmt, d->vidx, ts, AVSEEK_FLAG_BACKWARD);
    avcodec_flush_buffers(d->vctx);
    d->draining = 0;
    d->at_end = 0;
    d->have_current = 0;
    d->have_pending = 0;
    d->current_time = -1.0;
    d->pending_time = -1.0;
}

static int write_rgba(cw_decoder *d, const AVFrame *src, uint8_t *rgba,
                      int32_t out_w, int32_t out_h) {
    d->sws = sws_getCachedContext(d->sws, src->width, src->height, src->format,
                                  out_w, out_h, AV_PIX_FMT_RGBA, SWS_BILINEAR,
                                  NULL, NULL, NULL);
    if (!d->sws) {
        return CW_ERR_DECODE;
    }
    uint8_t *dst_data[4] = {rgba, NULL, NULL, NULL};
    int dst_linesize[4] = {out_w * 4, 0, 0, 0};
    sws_scale(d->sws, (const uint8_t *const *)src->data, src->linesize, 0,
              src->height, dst_data, dst_linesize);
    return CW_OK;
}

int cw_decoder_frame_at(cw_decoder *d, double t, uint8_t *rgba,
                        int32_t out_w, int32_t out_h) {
    if (!d || !rgba || out_w <= 0 || out_h <= 0) {
        return CW_ERR_ARG;
    }
    if (!d->vctx) {
        return CW_ERR_NO_VIDEO;
    }
    if (t < 0.0) {
        t = 0.0;
    }

    /* Seek when moving backwards or jumping far ahead. */
    if (d->current_time < 0.0 || t < d->current_time ||
        t - d->current_time > CW_SEEK_AHEAD_SECONDS) {
        reset_position(d, t);
    }

    /* Advance until `current` is the last frame at or before t. */
    for (;;) {
        if (d->have_pending) {
            if (d->pending_time > t && d->have_current) {
                break;
            }
            av_frame_unref(d->current);
            av_frame_move_ref(d->current, d->pending);
            d->current_time = d->pending_time;
            d->have_current = 1;
            d->have_pending = 0;
            continue;
        }
        if (d->at_end) {
            break;
        }
        if (next_video_frame(d, d->pending) < 0) {
            break;
        }
        d->pending_time = frame_time(d->pending, d->vstream);
        d->have_pending = 1;
        if (d->pending_time < 0.0) {
            /* No timestamp: treat the frame as shown now so the loop still advances. */
            d->pending_time = d->current_time < 0.0 ? t : d->current_time;
        }
    }

    if (!d->have_current) {
        if (!d->have_pending) {
            return CW_ERR_DECODE;
        }
        /* The first frame is already past t. Showing it is the closest match. */
        av_frame_unref(d->current);
        av_frame_move_ref(d->current, d->pending);
        d->current_time = d->pending_time;
        d->have_current = 1;
        d->have_pending = 0;
    }

    return write_rgba(d, d->current, rgba, out_w, out_h);
}
