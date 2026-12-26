#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <objc/runtime.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static IMP original_set_policy;
static IMP original_order_front;

static BOOL set_accessory_policy(id app, SEL selector, NSApplicationActivationPolicy policy) {
    return ((BOOL (*)(id, SEL, NSApplicationActivationPolicy))original_set_policy)(
        app, selector, NSApplicationActivationPolicyAccessory);
}

static void block_activation(id app, SEL selector) {}
static void block_activation_ignoring_other_apps(id app, SEL selector, BOOL flag) {}
static BOOL block_running_application_activation(id app, SEL selector, NSApplicationActivationOptions options) {
    return YES;
}

static void order_front_without_focus(NSWindow *window, SEL selector, id sender) {
    window.alphaValue = 0.0;
    window.ignoresMouseEvents = YES;
    ((void (*)(id, SEL, id))original_order_front)(window, @selector(orderFront:), sender);

    // Godot uses these delegate notifications to keep the viewport responsive.
    dispatch_async(dispatch_get_main_queue(), ^{
        id<NSWindowDelegate> delegate = window.delegate;
        if ([delegate respondsToSelector:@selector(windowDidBecomeKey:)]) {
            [delegate windowDidBecomeKey:[NSNotification notificationWithName:NSWindowDidBecomeKeyNotification object:window]];
        }
        if ([delegate respondsToSelector:@selector(windowDidBecomeMain:)]) {
            [delegate windowDidBecomeMain:[NSNotification notificationWithName:NSWindowDidBecomeMainNotification object:window]];
        }
    });
}

static NSRect keep_runtime_frame(NSWindow *window, SEL selector, NSRect frame, NSScreen *screen) {
    // The window is invisible, so the physical display's visible frame must
    // not limit the size of the rendered viewport.
    return frame;
}

static OSStatus block_process_type(const ProcessSerialNumber *process, ProcessApplicationTransformState state) {
    return noErr;
}

static CGError block_cursor_warp(CGPoint point) {
    return kCGErrorSuccess;
}

static CGError block_cursor_move(CGDirectDisplayID display, CGPoint point) {
    return kCGErrorSuccess;
}

#define INTERPOSE(replacement, original) \
    __attribute__((used, section("__DATA,__interpose"))) \
    static const struct { const void *replacement_fn; const void *original_fn; } interpose_##original = { \
        (const void *)(unsigned long)&replacement, (const void *)(unsigned long)&original \
    }
INTERPOSE(block_process_type, TransformProcessType);
INTERPOSE(block_cursor_warp, CGWarpMouseCursorPosition);
INTERPOSE(block_cursor_move, CGDisplayMoveCursorToPoint);

static IMP required_method(Class cls, SEL selector, IMP replacement) {
    Method method = class_getInstanceMethod(cls, selector);
    if (method == NULL) {
        fprintf(stderr, "[macos-inject] missing %s on %s\n", sel_getName(selector), class_getName(cls));
        _exit(1);
    }
    return replacement == NULL ? method_getImplementation(method) : method_setImplementation(method, replacement);
}

static void write_ready_marker(const char *marker) {
    pid_t pid = getpid();
    char *temporary = NULL;
    if (asprintf(&temporary, "%s.tmp.%d", marker, pid) < 0) {
        fprintf(stderr, "[macos-inject] cannot allocate ready marker path\n");
        _exit(1);
    }

    FILE *file = fopen(temporary, "wx");
    if (file == NULL) {
        fprintf(stderr, "[macos-inject] cannot open ready marker: %s\n", strerror(errno));
        free(temporary);
        _exit(1);
    }

    int written = fprintf(file, "pid=%d\n", pid);
    int closed = fclose(file);
    if (written < 0 || closed != 0 || rename(temporary, marker) != 0) {
        fprintf(stderr, "[macos-inject] cannot write ready marker: %s\n", strerror(errno));
        unlink(temporary);
        free(temporary);
        _exit(1);
    }
    free(temporary);
}

static dispatch_source_t parent_watchdog;

static void watch_supervisor(void) {
    const char *expected = getenv("GODOT_RUNTIME_MCP_PARENT_PID");
    if (expected == NULL) {
        return;
    }
    char *end = NULL;
    long parent = strtol(expected, &end, 10);
    if (end == expected || *end != '\0' || parent <= 1 || getppid() != parent) {
        _exit(0);
    }

    // Godot's OS.is_process_running only accepts child processes on Unix.
    // Reparenting changes getppid() even if the supervisor's PID is reused.
    parent_watchdog = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0,
        dispatch_get_global_queue(QOS_CLASS_UTILITY, 0));
    dispatch_source_set_timer(parent_watchdog, dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC),
        NSEC_PER_SEC, 100 * NSEC_PER_MSEC);
    dispatch_source_set_event_handler(parent_watchdog, ^{
        if (getppid() != parent) {
            _exit(0);
        }
    });
    dispatch_activate(parent_watchdog);
}

__attribute__((constructor)) static void install_window_hooks(void) {
    original_set_policy = required_method(NSApplication.class, @selector(setActivationPolicy:), (IMP)set_accessory_policy);
    required_method(NSApplication.class, @selector(activate), (IMP)block_activation);
    required_method(NSApplication.class, @selector(activateIgnoringOtherApps:), (IMP)block_activation_ignoring_other_apps);
    required_method(NSRunningApplication.class, @selector(activateWithOptions:), (IMP)block_running_application_activation);
    original_order_front = required_method(NSWindow.class, @selector(orderFront:), NULL);
    required_method(NSWindow.class, @selector(makeKeyAndOrderFront:), (IMP)order_front_without_focus);
    required_method(NSWindow.class, @selector(makeKeyWindow), (IMP)block_activation);
    required_method(NSWindow.class, @selector(constrainFrameRect:toScreen:), (IMP)keep_runtime_frame);

    const char *marker = getenv("GODOT_RUNTIME_MCP_INJECT_READY");
    if (marker != NULL && *marker != '\0') {
        watch_supervisor();
        write_ready_marker(marker);
    }
}
