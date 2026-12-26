// Waits, or attaches to another process as a debugger does and stays attached.
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ptrace.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

int main(int argc, char **argv) {
    // It ends by itself when the test does not end it.
    alarm(60);
    if (argc == 4 && strcmp(argv[1], "attach") == 0) {
        pid_t target = atoi(argv[2]);
        if (ptrace(PT_ATTACH, target, 0, 0) != 0) {
            return 1;
        }
        int status;
        waitpid(target, &status, 0);
        FILE *said = fopen(argv[3], "w");
        if (said == NULL) {
            return 1;
        }
        fclose(said);
    }
    for (;;) {
        pause();
    }
}
