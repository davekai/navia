// stands in for libva at link time. the real libraries are opened the first time a VA-API display is asked for, so
// the app starts on machines without them and FFmpeg moves on to the next decoder there.
#include <dlfcn.h>
#include <pthread.h>
#include <stddef.h>

#include <va/va.h>
#include <va/va_drm.h>

#define STATUS(X) \
    X(vaAcquireBufferHandle, (VADisplay d, VABufferID b, VABufferInfo *i), (d, b, i)) \
    X(vaBeginPicture, (VADisplay d, VAContextID c, VASurfaceID s), (d, c, s)) \
    X(vaCreateBuffer, (VADisplay d, VAContextID c, VABufferType t, unsigned s, unsigned n, void *p, VABufferID *b), (d, c, t, s, n, p, b)) \
    X(vaCreateConfig, (VADisplay d, VAProfile p, VAEntrypoint e, VAConfigAttrib *a, int n, VAConfigID *c), (d, p, e, a, n, c)) \
    X(vaCreateContext, (VADisplay d, VAConfigID c, int w, int h, int f, VASurfaceID *s, int n, VAContextID *o), (d, c, w, h, f, s, n, o)) \
    X(vaCreateImage, (VADisplay d, VAImageFormat *f, int w, int h, VAImage *i), (d, f, w, h, i)) \
    X(vaCreateSurfaces, (VADisplay d, unsigned f, unsigned w, unsigned h, VASurfaceID *s, unsigned n, VASurfaceAttrib *a, unsigned m), (d, f, w, h, s, n, a, m)) \
    X(vaDeriveImage, (VADisplay d, VASurfaceID s, VAImage *i), (d, s, i)) \
    X(vaDestroyBuffer, (VADisplay d, VABufferID b), (d, b)) \
    X(vaDestroyConfig, (VADisplay d, VAConfigID c), (d, c)) \
    X(vaDestroyContext, (VADisplay d, VAContextID c), (d, c)) \
    X(vaDestroyImage, (VADisplay d, VAImageID i), (d, i)) \
    X(vaDestroySurfaces, (VADisplay d, VASurfaceID *s, int n), (d, s, n)) \
    X(vaEndPicture, (VADisplay d, VAContextID c), (d, c)) \
    X(vaExportSurfaceHandle, (VADisplay d, VASurfaceID s, uint32_t t, uint32_t f, void *o), (d, s, t, f, o)) \
    X(vaGetDisplayAttributes, (VADisplay d, VADisplayAttribute *a, int n), (d, a, n)) \
    X(vaGetImage, (VADisplay d, VASurfaceID s, int x, int y, unsigned w, unsigned h, VAImageID i), (d, s, x, y, w, h, i)) \
    X(vaInitialize, (VADisplay d, int *major, int *minor), (d, major, minor)) \
    X(vaMapBuffer, (VADisplay d, VABufferID b, void **p), (d, b, p)) \
    X(vaPutImage, (VADisplay d, VASurfaceID s, VAImageID i, int x, int y, unsigned w, unsigned h, int dx, int dy, unsigned dw, unsigned dh), (d, s, i, x, y, w, h, dx, dy, dw, dh)) \
    X(vaQueryConfigProfiles, (VADisplay d, VAProfile *p, int *n), (d, p, n)) \
    X(vaQueryImageFormats, (VADisplay d, VAImageFormat *f, int *n), (d, f, n)) \
    X(vaQuerySurfaceAttributes, (VADisplay d, VAConfigID c, VASurfaceAttrib *a, unsigned *n), (d, c, a, n)) \
    X(vaReleaseBufferHandle, (VADisplay d, VABufferID b), (d, b)) \
    X(vaRenderPicture, (VADisplay d, VAContextID c, VABufferID *b, int n), (d, c, b, n)) \
    X(vaSetDriverName, (VADisplay d, char *n), (d, n)) \
    X(vaSyncSurface, (VADisplay d, VASurfaceID s), (d, s)) \
    X(vaTerminate, (VADisplay d), (d)) \
    X(vaUnmapBuffer, (VADisplay d, VABufferID b), (d, b))

#define OTHERS(X) \
    X(const char *, vaErrorStr, (VAStatus s), (s)) \
    X(const char *, vaQueryVendorString, (VADisplay d), (d)) \
    X(int, vaMaxNumImageFormats, (VADisplay d), (d)) \
    X(int, vaMaxNumProfiles, (VADisplay d), (d)) \
    X(VAMessageCallback, vaSetErrorCallback, (VADisplay d, VAMessageCallback c, void *u), (d, c, u)) \
    X(VAMessageCallback, vaSetInfoCallback, (VADisplay d, VAMessageCallback c, void *u), (d, c, u))

static struct {
#define STATUS_MEMBER(name, params, args) VAStatus (*name) params;
#define MEMBER(ret, name, params, args) ret (*name) params;
    STATUS(STATUS_MEMBER)
    OTHERS(MEMBER)
    VAStatus (*vaMapBuffer2)(VADisplay, VABufferID, void **, uint32_t);
    VADisplay (*vaGetDisplayDRM)(int);
} va;

static int loaded;

static void load(void) {
    void *core = dlopen("libva.so.2", RTLD_NOW | RTLD_LOCAL);
    void *drm = core ? dlopen("libva-drm.so.2", RTLD_NOW | RTLD_LOCAL) : NULL;
    if (!drm)
        return;
#define STATUS_FIND(name, params, args) if (!(*(void **)&va.name = dlsym(core, #name))) return;
#define FIND(ret, name, params, args) STATUS_FIND(name, params, args)
    STATUS(STATUS_FIND)
    OTHERS(FIND)
    if (!(*(void **)&va.vaGetDisplayDRM = dlsym(drm, "vaGetDisplayDRM")))
        return;
    // new in libva 2.21.
    *(void **)&va.vaMapBuffer2 = dlsym(core, "vaMapBuffer2");
    loaded = 1;
}

// every other call needs the display this returns, so nothing below runs without the libraries.
VADisplay vaGetDisplayDRM(int fd) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, load);
    return loaded ? va.vaGetDisplayDRM(fd) : NULL;
}

VAStatus vaMapBuffer2(VADisplay d, VABufferID b, void **p, uint32_t flags) {
    return va.vaMapBuffer2 ? va.vaMapBuffer2(d, b, p, flags) : va.vaMapBuffer(d, b, p);
}

#define STATUS_FORWARD(name, params, args) VAStatus name params { return va.name args; }
#define FORWARD(ret, name, params, args) ret name params { return va.name args; }
STATUS(STATUS_FORWARD)
OTHERS(FORWARD)
