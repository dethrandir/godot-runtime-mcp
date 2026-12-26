#include <stdio.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc != 3 || strcmp(argv[1], "--headless") != 0 || strcmp(argv[2], "--version") != 0) {
        return 2;
    }

    FILE *pidfile = fopen("preflight.pid", "w");
    if (pidfile == NULL) {
        return 1;
    }
    int written = fprintf(pidfile, "%d\n", getpid());
    if (fclose(pidfile) != 0 || written < 0) {
        return 1;
    }

    sleep(30);
    return 0;
}
