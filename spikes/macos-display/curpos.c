#include <ApplicationServices/ApplicationServices.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int main(int argc, char **argv) {
	if (argc == 4 && !strcmp(argv[1], "set")) {
		CGWarpMouseCursorPosition(CGPointMake(atof(argv[2]), atof(argv[3])));
		return 0;
	}
	CGEventRef e = CGEventCreate(NULL);
	CGPoint p = CGEventGetLocation(e);
	printf("%.0f,%.0f\n", p.x, p.y);
	return 0;
}
