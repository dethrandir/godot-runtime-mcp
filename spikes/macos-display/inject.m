#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <objc/runtime.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const char *mode = "accessory";
static IMP orig_setPolicy, orig_orderFront;

#define L(...) do { fprintf(stderr, "[inject] " __VA_ARGS__); fputc('\n', stderr); } while (0)

static BOOL my_setPolicy(id self, SEL _cmd, NSApplicationActivationPolicy p) {
	NSApplicationActivationPolicy np = strstr(mode, "prohibited") ? NSApplicationActivationPolicyProhibited : NSApplicationActivationPolicyAccessory;
	L("setActivationPolicy %ld -> %ld", (long)p, (long)np);
	return ((BOOL (*)(id, SEL, NSApplicationActivationPolicy))orig_setPolicy)(self, _cmd, np);
}
static void my_activateIgnoring(id self, SEL _cmd, BOOL b) { L("blocked activateIgnoringOtherApps:"); }
static void my_activate(id self, SEL _cmd) { L("blocked activate"); }
static BOOL my_runningActivate(id self, SEL _cmd, NSApplicationActivationOptions o) { L("blocked activateWithOptions:"); return YES; }
static void fake_key(NSWindow *w) {
	if (!strstr(mode, "focus")) return;
	dispatch_async(dispatch_get_main_queue(), ^{
		id d = w.delegate;
		if ([d respondsToSelector:@selector(windowDidBecomeKey:)]) {
			L("fake windowDidBecomeKey");
			[d windowDidBecomeKey:[NSNotification notificationWithName:NSWindowDidBecomeKeyNotification object:w]];
		}
		if ([d respondsToSelector:@selector(windowDidBecomeMain:)]) {
			[d windowDidBecomeMain:[NSNotification notificationWithName:NSWindowDidBecomeMainNotification object:w]];
		}
	});
}
static void my_makeKeyAndOrderFront(id self, SEL _cmd, id sender) {
	NSWindow *w = (NSWindow *)self;
	if (strstr(mode, "alpha0")) {
		[w setAlphaValue:0.0];
		[w setIgnoresMouseEvents:YES];
	}
	L("makeKeyAndOrderFront -> orderFront (alpha=%.1f)", w.alphaValue);
	((void (*)(id, SEL, id))orig_orderFront)(self, @selector(orderFront:), sender);
	fake_key(w);
}
static void my_makeKeyWindow(id self, SEL _cmd) { L("blocked makeKeyWindow"); }

static OSStatus my_TransformProcessType(const ProcessSerialNumber *psn, ProcessApplicationTransformState st) { L("blocked TransformProcessType %u", (unsigned)st); return 0; }
static CGError my_CGWarpMouseCursorPosition(CGPoint p) { L("blocked CGWarpMouseCursorPosition"); return kCGErrorSuccess; }
static CGError my_CGDisplayMoveCursorToPoint(CGDirectDisplayID d, CGPoint p) { L("blocked CGDisplayMoveCursorToPoint"); return kCGErrorSuccess; }

#define INTERPOSE(rep, orig) __attribute__((used)) static struct { const void *r; const void *o; } _ip_##orig __attribute__((section("__DATA,__interpose"))) = { (const void *)(unsigned long)&rep, (const void *)(unsigned long)&orig }
INTERPOSE(my_TransformProcessType, TransformProcessType);
INTERPOSE(my_CGWarpMouseCursorPosition, CGWarpMouseCursorPosition);
INTERPOSE(my_CGDisplayMoveCursorToPoint, CGDisplayMoveCursorToPoint);

static void swz(Class c, SEL s, IMP imp, IMP *orig) {
	Method m = class_getInstanceMethod(c, s);
	if (!m) { L("missing %s", sel_getName(s)); return; }
	IMP o = method_setImplementation(m, imp);
	if (orig) *orig = o;
}

__attribute__((constructor)) static void spike_init(void) {
	const char *m = getenv("SPIKE_INJECT_MODE");
	if (m) mode = m;
	L("loaded mode=%s", mode);
	swz([NSApplication class], @selector(setActivationPolicy:), (IMP)my_setPolicy, &orig_setPolicy);
	swz([NSApplication class], @selector(activateIgnoringOtherApps:), (IMP)my_activateIgnoring, NULL);
	swz([NSApplication class], @selector(activate), (IMP)my_activate, NULL);
	swz([NSRunningApplication class], @selector(activateWithOptions:), (IMP)my_runningActivate, NULL);
	swz([NSWindow class], @selector(makeKeyAndOrderFront:), (IMP)my_makeKeyAndOrderFront, NULL);
	swz([NSWindow class], @selector(makeKeyWindow), (IMP)my_makeKeyWindow, NULL);
	orig_orderFront = method_getImplementation(class_getInstanceMethod([NSWindow class], @selector(orderFront:)));
}
