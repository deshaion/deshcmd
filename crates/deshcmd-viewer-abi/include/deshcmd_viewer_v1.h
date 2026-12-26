#ifndef DESHCMD_VIEWER_V1_H
#define DESHCMD_VIEWER_V1_H
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DV_ABI_MAJOR 1u
#define DV_ABI_MINOR 3u
#define DV_DOCUMENT_BLOCK_BYTES UINT64_C(32)
#define DV_DOCUMENT UINT64_C(1)
#define DV_SURFACE UINT64_C(2)
#define DV_PAGED_SURFACE UINT64_C(4)
#define DV_PAGE_METADATA_BYTES UINT64_C(8)
#define DV_SHOW_PAGE UINT64_C(1)
/* Independent requests, including requests for different sessions, may overlap. */
#define DV_CONCURRENT UINT64_C(1)

typedef uint32_t dv_status;
enum { DV_OK, DV_SKIP, DV_UNSUPPORTED, DV_CANCELLED, DV_LIMIT, DV_ERROR };
enum { DV_UNIX_PATH = 1, DV_WINDOWS_PATH };
enum { DV_PARAGRAPH = 1, DV_HEADING, DV_CODE, DV_LIST_ITEM };
/* Styled sink only. The text already includes the list marker and indentation. */
enum { DV_LIST_LINE = 5 };
enum { DV_EMPHASIS = 1, DV_STRONG = 2, DV_INLINE_CODE = 4, DV_STRIKETHROUGH = 8 };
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
 * surface. Stop if a sink rejects data. Poll cancellation between chunks.
 * Failures discard any emitted output. No exceptions or panics may unwind
 * across the boundary. The library stays loaded until process exit.
 */
const dv_header *deshcmd_viewer_v1(void);

#ifdef __cplusplus
}
#endif
#endif
