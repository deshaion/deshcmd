#ifndef DESHCMD_VIEWER_V1_H
#define DESHCMD_VIEWER_V1_H
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DV_ABI_MAJOR 1u
#define DV_ABI_MINOR 6u
#define DV_DOCUMENT_BLOCK_BYTES UINT64_C(32)
#define DV_DOCUMENT UINT64_C(1)
/* Host request capability for extended text styles. */
#define DV_DOCUMENT_DECORATIONS UINT64_C(64)
/* Host request capability for local document image references. */
#define DV_DOCUMENT_IMAGES UINT64_C(128)
/* Host request capability for document link destinations. */
#define DV_DOCUMENT_LINKS UINT64_C(256)
#define DV_DOCUMENT_MATH UINT64_C(1024)
/* When advertised, a viewer may send one presentation before its document.
 * Call styled_block with DV_PARAGRAPH, a UTF-8 JSON object (<= 2048 bytes),
 * and one DV_PRESENTATION run spanning the entire object. Normal document
 * budget charges apply. The record is excluded from displayed/copied text.
 * Required: "version":1. Optional fields:
 * background, foreground, code, link, strong, quote, divider, destination:
 *   RGB arrays [r,g,b] of bytes
 * heading_colors: six RGB arrays; heading_percent: six integers 75..200
 * monospace, shade_code, space_lists: booleans
 * font_size: integer 8..32 points; margins: [horizontal,vertical] 0..48.
 * Omitted fields use host defaults. */
#define DV_DOCUMENT_PRESENTATION UINT64_C(512)
#define DV_PRESENTATION (1u << 12)
#define DV_MAX_PRESENTATION_BYTES 2048
#define DV_SURFACE UINT64_C(2)
#define DV_PAGED_SURFACE UINT64_C(4)
#define DV_PAGE_METADATA_BYTES UINT64_C(8)
#define DV_SHOW_PAGE UINT64_C(1)
#define DV_AUDIO UINT64_C(8)
#define DV_SEEK_AUDIO UINT64_C(2)
#define DV_VIDEO UINT64_C(32)
#define DV_VIDEO_RATE 48000u
#define DV_VIDEO_SEEK 9u
#define DV_VIDEO_NEXT 10u
#define DV_INTERACTION UINT64_C(16)
#define DV_CONTROL_BYTES UINT64_C(64)
#define DV_MAX_CONTROLS 64u
#define DV_BUTTON 1u
#define DV_TOGGLE 2u
#define DV_SLIDER 3u
#define DV_LABEL 4u
#define DV_ROW 5u
#define DV_MENU 6u
#define DV_END_MENU 7u
#define DV_TRANSPORT 8u
#define DV_TIMELINE 9u
#define DV_GAIN 10u
#define DV_CLOCK 11u
#define DV_ON_RESIZE 1u
#define DV_ON_POINTER 2u
#define DV_ON_SCROLL 4u
#define DV_KEY_PAGE_UP 1u
#define DV_KEY_PAGE_DOWN 2u
#define DV_KEY_MINUS 3u
#define DV_KEY_PLUS 4u
#define DV_KEY_SPACE 5u
#define DV_KEY_LEFT 6u
#define DV_KEY_RIGHT 7u
#define DV_KEY_UP 8u
#define DV_KEY_DOWN 9u
#define DV_POINTER_CLICK 4u
#define DV_POINTER_DRAG 5u
#define DV_POINTER_RELEASE 6u
#define DV_SCROLL 7u
#define DV_UI_TICK 8u
#define DV_MAX_PCM_FRAMES 4096u
/* Independent requests, including requests for different sessions, may overlap. */
#define DV_CONCURRENT UINT64_C(1)

typedef uint32_t dv_status;
enum { DV_OK, DV_SKIP, DV_UNSUPPORTED, DV_CANCELLED, DV_LIMIT, DV_ERROR };
enum { DV_UNIX_PATH = 1, DV_WINDOWS_PATH };
enum { DV_PARAGRAPH = 1, DV_HEADING, DV_CODE, DV_LIST_ITEM };
/* Styled sink only. The text already includes the list marker and indentation. */
enum { DV_LIST_LINE = 5 };
enum { DV_EMPHASIS = 1, DV_STRONG = 2, DV_INLINE_CODE = 4, DV_STRIKETHROUGH = 8,
       DV_LINK = 16, DV_QUOTE = 32, DV_RULE = 64,
       /* A paragraph with a single full-span run and UTF-8 'alt NUL destination'. */
       DV_IMAGE = 128 };
/* Heading level (1–6) in a heading block's styled runs. Zero uses the default. */
enum { DV_HEADING_LEVEL_SHIFT = 8, DV_HEADING_LEVEL_MASK = 7 << DV_HEADING_LEVEL_SHIFT };
/* Visible destination after its DV_LINK-styled label and the separator " (". */
enum { DV_LINK_TARGET = 1 << 11 };
/* TeX source with dollar delimiters. Display math covers a whole paragraph. */
enum { DV_INLINE_MATH = 1 << 13, DV_DISPLAY_MATH = 1 << 14 };
enum { DV_ACTION = 1, DV_RESIZE, DV_TICK };

typedef struct {
    const uint8_t *data;
    uint64_t len;
} dv_span;

typedef struct {
    uint32_t size;
    uint32_t path_kind;
    /* Unix bytes or little-endian Windows UTF-16, without a terminator. */
    dv_span path;
    uint64_t revision;
    uint32_t width, height, scale_milli;
    /* Includes DV_DOCUMENT_BLOCK_BYTES per block when DV_DOCUMENT is available. */
    uint64_t max_bytes, views;
    void *context;
    uint32_t (*is_cancelled)(void *context);
} dv_request;

/* When size includes this tail, surfaces may use its separate budget. */
typedef struct {
    dv_request prefix;
    uint64_t surface_max_bytes;
} dv_request_with_surface_budget;

/* Optional v1.5 tail on PCM steps. The latest accepted toggle and slider
 * values are borrowed for this call. count is at most DV_MAX_CONTROLS.
 * UI events and audio decoding use separate sessions. Changing a setting
 * replaces buffered audio with an absolute seek at the current position. */
typedef struct {
    uint64_t action;
    int64_t value;
} dv_control_value;

typedef struct {
    dv_request_with_surface_budget prefix;
    const dv_control_value *values;
    uint32_t count;
} dv_request_with_controls;

typedef struct {
    uint32_t size;
    uint32_t kind;
    uint64_t action;
    int64_t value;
} dv_event;

typedef struct {
    uint32_t size;
    void *context;
    dv_status (*block)(void *context, uint32_t kind, dv_span utf8);
    dv_status (*surface)(void *context, uint32_t width, uint32_t height,
                        uint32_t stride, dv_span rgba);
} dv_sink;

/* Ranges are nonempty, sorted, disjoint, and fall on UTF-8 boundaries. */
typedef struct {
    uint32_t start, end, styles;
} dv_text_run;

/* Check size before reading this tail. Each run costs 12 budget bytes. */
typedef struct {
    dv_sink prefix;
    dv_status (*styled_block)(void *context, uint32_t kind, dv_span utf8,
                              const dv_text_run *runs, uint32_t run_count);
} dv_sink_with_styles;

/*
 * Check size before reading the v1.3 tail. A paged surface costs the RGBA byte
 * length plus DV_PAGE_METADATA_BYTES. The first snapshot is page 1.
 * DV_ACTION / DV_SHOW_PAGE supplies the absolute one-based page in value.
 * Render that page fitted within request.width and request.height (pixels).
 */
typedef struct {
    dv_sink_with_styles prefix;
    dv_status (*paged_surface)(void *context, uint32_t width, uint32_t height,
                                uint32_t stride, dv_span rgba, uint32_t page,
                                uint32_t page_count);
} dv_sink_with_pages;

/*
 * Check size and negotiate DV_AUDIO before using the v1.4 tail.
 * Prepare and prefetch emit audio_info only. Rate is 8000 to 192000 Hz,
 * frames is the source duration (0 if unknown), and the optional UTF-8 title
 * is at most 4096 bytes. The snapshot costs title.len + 16 budget bytes.
 * After open, DV_ACTION / DV_SEEK_AUDIO decodes from the absolute source
 * frame in value. DV_TICK continues from the end of the last batch.
 * Each successful audio step emits exactly one PCM batch. The span is
 * frame_count interleaved stereo pairs of native float in [-1, 1] at the
 * advertised rate, costing 8 bytes per frame. end is 0 or 1, and an empty
 * batch requires end=1. The host may supersede a call with an absolute seek.
 */
typedef struct {
    dv_sink_with_pages prefix;
    dv_status (*audio_info)(void *context, uint32_t rate, uint64_t frames,
                            dv_span title);
    dv_status (*pcm)(void *context, const float *stereo, uint32_t frame_count,
                     uint32_t end);
} dv_sink_with_audio;

/*
 * v1.5 interaction.v1 augments one negotiated base snapshot. Check size and
 * request.views. Call interaction once, then up to DV_MAX_CONTROLS controls.
 * flags = DV_ON_RESIZE | DV_ON_POINTER | DV_ON_SCROLL as needed. tick_ms
 * is zero or 16..60000 (one DV_UI_TICK after display). zoom_milli is
 * 100..4000, with 1000 fitting the viewport. Input and zoom apply to surfaces.
 * Each declaration costs DV_CONTROL_BYTES plus label bytes (UTF-8, <=1024).
 * Use unique nonzero action IDs >2 for buttons, toggles and sliders. A button
 * emits DV_ACTION with value 1, toggles emit 0/1, sliders emit an integer in
 * [min,max]. A button may have one unique DV_KEY_* shortcut (0 for none).
 * DV_MENU contains buttons/toggles until DV_END_MENU. DV_ROW starts a new row.
 * DV_TRANSPORT, DV_TIMELINE, DV_GAIN and DV_CLOCK bind to host audio services.
 * All other fields must be zero when unused, enabled is 0 or 1.
 * Pointer events carry image pixel x in action and y in value. DV_SCROLL
 * carries signed vertical points in value. DV_RESIZE updates request bounds.
 * Each UI step returns another complete interactive snapshot.
 */
typedef struct {
    dv_sink_with_audio prefix;
    dv_status (*interaction)(void *context, uint32_t flags, uint32_t tick_ms,
                             uint32_t zoom_milli);
    dv_status (*control)(void *context, uint32_t kind, uint64_t action,
                         dv_span label, uint32_t enabled, int64_t value,
                         int64_t min, int64_t max, uint32_t shortcut);
} dv_sink_with_interaction;

/*
 * v1.6 video.v1. A poster is a static tightly packed sRGB RGBA8 snapshot
 * with positive duration and has_audio set to 0 or 1. The duration and all
 * timestamps use 48 kHz ticks from media start. The poster costs 16 bytes
 * plus the pixels. Video uses the interaction.v1 media controls.
 * DV_VIDEO_SEEK gives an absolute position in event.value. Emit the frame
 * at that position. DV_VIDEO_NEXT emits the next strictly later frame.
 * Pixel dimensions obey the request bounds and stay fixed for one seek.
 * A zero-size, empty frame with timestamp 0 marks end of stream. A timed
 * frame costs 8 bytes plus the pixels. PCM runs in a separate session with
 * the audio.v1 events, stereo at 48 kHz, time-aligned to the video.
 */
typedef struct {
    dv_sink_with_interaction prefix;
    dv_status (*video_poster)(void *context, uint64_t duration, uint32_t has_audio,
                              uint32_t width, uint32_t height, dv_span rgba);
    dv_status (*video_frame)(void *context, uint64_t timestamp, uint32_t width,
                             uint32_t height, dv_span rgba);
} dv_sink_with_video;

typedef struct {
    uint32_t size, major, minor;
    dv_span plugin_id;
    uint64_t required_features, optional_features, views;
} dv_header;

typedef dv_status (*dv_render)(const dv_request *, const dv_sink *);
typedef dv_status (*dv_open)(const dv_request *, void **session);
typedef dv_status (*dv_step)(void *session, const dv_request *, const dv_event *,
                             const dv_sink *);
typedef void (*dv_close)(void *session);

typedef struct {
    dv_header header;
    dv_render prepare;
} dv_prefix;

typedef struct {
    dv_prefix prefix;
    dv_render prefetch;
    dv_open open;
    dv_step step;
    dv_close close;
} dv_table;

/*
 * Export this symbol with the platform's default C calling convention. Return
 * the start of an immutable, static table, with header.size set to its total
 * byte size. Optional function pointers may be NULL or omitted at the tail.
 * Provide open, step and close as a group. On success open writes a non-NULL
 * handle. On failure it leaves the output slot untouched. A session is used
 * and closed once on its owning worker and its calls never overlap.
 *
 * Borrow request, event, sink and callback contexts only during the call.
 * Invoke callbacks synchronously, on the calling thread. Each successful
 * render emits one or more UTF-8 blocks or a single tightly packed sRGB RGBA8
 * surface, audio metadata snapshot, or PCM batch. Stop if a sink rejects
 * data. Poll cancellation between chunks.
 * Failures discard any emitted output. No exceptions or panics may unwind
 * across the boundary. The library stays loaded until process exit.
 */
const dv_header *deshcmd_viewer_v1(void);

#ifdef __cplusplus
}
#endif
#endif
