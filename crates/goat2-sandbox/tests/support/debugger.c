// Waits, or attaches to the process whose number appears in a file, as a debugger does, and stays attached.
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
        int number = 0;
        while (number == 0) {
            FILE *named = fopen(argv[2], "r");
            if (named != NULL) {
                if (fscanf(named, "%d.", &number) != 1) {
                    number = 0;
                }
                fclose(named);
            }
            usleep(10000);
        }
        pid_t target = number;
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
