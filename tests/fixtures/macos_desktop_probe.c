#include <ApplicationServices/ApplicationServices.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static double window_number(CFDictionaryRef window, CFStringRef key) {
    CFNumberRef value = CFDictionaryGetValue(window, key);
    double number = 0;
    if (value != NULL) {
        CFNumberGetValue(value, kCFNumberDoubleType, &number);
    }
    return number;
}

int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "cursor") == 0) {
        CGEventRef event = CGEventCreate(NULL);
        if (event == NULL) {
            return 1;
        }
        CGPoint point = CGEventGetLocation(event);
        printf("%.3f,%.3f\n", point.x, point.y);
        CFRelease(event);
        return 0;
    }
    if (argc == 3 && strcmp(argv[1], "windows") == 0) {
        int pid = atoi(argv[2]);
        CFArrayRef windows = CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
            kCGNullWindowID);
        if (windows == NULL || pid <= 0) {
            if (windows != NULL) {
                CFRelease(windows);
            }
            return 1;
        }
        int visible = 0;
        for (CFIndex i = 0; i < CFArrayGetCount(windows); i++) {
            CFDictionaryRef window = CFArrayGetValueAtIndex(windows, i);
            if (window_number(window, kCGWindowOwnerPID) == pid &&
                window_number(window, kCGWindowLayer) == 0 &&
                window_number(window, kCGWindowAlpha) > 0.0) {
                visible++;
            }
        }
        printf("%d\n", visible);
        CFRelease(windows);
        return 0;
    }
    return 2;
}
