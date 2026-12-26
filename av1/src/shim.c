// A small C face over SVT-AV1's encoder for src/lib.rs: settings by name (as SVT-AV1's own
// command line takes them), one 8-bit 4:2:0 picture in, its packets out.
#include "EbSvtAv1Enc.h"
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct PanoAv1 {
    EbComponentType *handle;
    EbSvtAv1EncConfiguration config;
    EbBufferHeaderType input;
    EbSvtIOFormat planes;
    EbBufferHeaderType *packet;
    int initialised;
} PanoAv1;

// SVT-AV1's last error, for the message when it refuses something. Its other lines
// (what it chose, its version) go nowhere: Panoram has no console.
static char last_said[256];

static void on_log(void *context, SvtAv1LogLevel level, const char *tag, const char *fmt, va_list args) {
    (void)context;
    (void)tag;
    if (level <= SVT_AV1_LOG_ERROR) vsnprintf(last_said, sizeof last_said, fmt, args);
}

static void say(char *err, size_t len, const char *what, const char *key, const char *value) {
    if (!err || !len) return;
    snprintf(err, len, "%s%s%s%s%s%s%s", what, key ? " " : "", key ? key : "", value ? "=" : "", value ? value : "",
             last_said[0] ? ": " : "", last_said);
    size_t n = strlen(err);
    while (n && (err[n - 1] == '\n' || err[n - 1] == ' ')) err[--n] = 0;
}

static void release_packet(PanoAv1 *e) {
    if (e->packet) svt_av1_enc_release_out_buffer(&e->packet);
    e->packet = NULL;
}

void pano_av1_free(PanoAv1 *e) {
    if (!e) return;
    release_packet(e);
    if (e->handle) {
        if (e->initialised) svt_av1_enc_deinit(e->handle);
        svt_av1_enc_deinit_handle(e->handle);
    }
    free(e);
}

// A new encoder with these settings (names and values as SVT-AV1's parse_parameter takes them),
// or NULL with the reason in err.
PanoAv1 *pano_av1_new(const char *const *keys, const char *const *values, size_t count, char *err, size_t err_len) {
    static int logging;
    if (!logging) {
        svt_av1_set_log_callback(on_log, NULL);
        logging = 1;
    }
    last_said[0] = 0;
    PanoAv1 *e = calloc(1, sizeof(PanoAv1));
    if (!e) {
        say(err, err_len, "out of memory", NULL, NULL);
        return NULL;
    }
    if (svt_av1_enc_init_handle(&e->handle, &e->config) != EB_ErrorNone) {
        say(err, err_len, "the encoder could not start", NULL, NULL);
        e->handle = NULL;
        pano_av1_free(e);
        return NULL;
    }
    for (size_t i = 0; i < count; i++) {
        if (svt_av1_enc_parse_parameter(&e->config, keys[i], values[i]) != EB_ErrorNone) {
            say(err, err_len, "the encoder refused", keys[i], values[i]);
            pano_av1_free(e);
            return NULL;
        }
    }
    if (svt_av1_enc_set_parameter(e->handle, &e->config) != EB_ErrorNone) {
        say(err, err_len, "the encoder refused its settings", NULL, NULL);
        pano_av1_free(e);
        return NULL;
    }
    if (svt_av1_enc_init(e->handle) != EB_ErrorNone) {
        say(err, err_len, "the encoder could not start", NULL, NULL);
        pano_av1_free(e);
        return NULL;
    }
    e->initialised = 1;
    e->input.size = sizeof(EbBufferHeaderType);
    e->input.p_buffer = (uint8_t *)&e->planes;
    return e;
}

// Sends one picture (the encoder copies it). key: start a new key frame here. 0 on success.
int pano_av1_send(PanoAv1 *e, const uint8_t *y, const uint8_t *u, const uint8_t *v, uint32_t y_stride,
                  uint32_t uv_stride, int64_t pts, int key) {
    e->planes.luma = (uint8_t *)y;
    e->planes.cb = (uint8_t *)u;
    e->planes.cr = (uint8_t *)v;
    e->planes.y_stride = y_stride;
    e->planes.cb_stride = uv_stride;
    e->planes.cr_stride = uv_stride;
    uint32_t w = e->config.source_width, h = e->config.source_height;
    e->input.n_filled_len = w * h + 2 * ((w + 1) / 2) * ((h + 1) / 2);
    e->input.n_alloc_len = e->input.n_filled_len;
    e->input.flags = 0;
    e->input.pts = pts;
    e->input.pic_type = key ? EB_AV1_KEY_PICTURE : EB_AV1_INVALID_PICTURE;
    e->input.metadata = NULL;
    return svt_av1_enc_send_picture(e->handle, &e->input) == EB_ErrorNone ? 0 : -1;
}

// Says no more pictures come. 0 on success.
int pano_av1_finish(PanoAv1 *e) {
    EbBufferHeaderType end;
    memset(&end, 0, sizeof end);
    end.size = sizeof(EbBufferHeaderType);
    end.flags = EB_BUFFERFLAG_EOS;
    return svt_av1_enc_send_picture(e->handle, &end) == EB_ErrorNone ? 0 : -1;
}

// The next packet, one per picture sent and in the order sent: 1 with one (its bytes stay valid
// until the next call), 2 with the last one, 0 when none is ready yet, 3 when the end came with
// no packet, -1 on an error. finished: pano_av1_finish was called (waits for each packet).
int pano_av1_receive(PanoAv1 *e, int finished, const uint8_t **data, size_t *len, int64_t *pts) {
    release_packet(e);
    EbErrorType r = svt_av1_enc_get_packet(e->handle, &e->packet, finished ? 1 : 0);
    if (r == EB_NoErrorEmptyQueue) {
        e->packet = NULL;
        return 0;
    }
    if (r != EB_ErrorNone || !e->packet) {
        e->packet = NULL;
        return -1;
    }
    int last = (e->packet->flags & EB_BUFFERFLAG_EOS) != 0;
    if (last && e->packet->n_filled_len == 0) {
        release_packet(e);
        return 3;
    }
    *data = e->packet->p_buffer;
    *len = e->packet->n_filled_len;
    *pts = e->packet->pts;
    return last ? 2 : 1;
}

// SVT-AV1's version, for logs.
const char *pano_av1_version(void) { return svt_av1_get_version(); }
