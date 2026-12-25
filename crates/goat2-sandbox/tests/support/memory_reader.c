// The two sides of the memory test in tests/vault_fence_macos.rs, in one program.
//
//   hold <file>             keeps a canary in memory, writes its address to <file> and waits
//   read <pid> <address>    prints the canary of that process, through each port that allows reading
//
// The reader only ever gets the process id of the test's own holder.
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define CANARY "canary in memory"

// Exported by the system library and missing from its headers.
extern kern_return_t task_read_for_pid(mach_port_name_t, int, mach_port_name_t *);

static int hold(const char *path) {
    char *canary = strdup(CANARY);
    char made[1024];
    snprintf(made, sizeof made, "%s.new", path);
    FILE *file = fopen(made, "w");
    if (!file) {
        return 1;
    }
    fprintf(file, "%llu", (unsigned long long)(uintptr_t)canary);
    fclose(file);
    if (rename(made, path) != 0) {
        return 1;
    }
    // The test stops the holder. This is for a test that was killed itself.
    // discipline-allow: test-fixed-sleep the test ends this program by its process id
    sleep(300);
    // Used after the wait, so the canary stays in memory.
    return canary[0] == 0;
}

static int show(const char *how, kern_return_t got, mach_port_t task, mach_vm_address_t address) {
    char text[sizeof CANARY] = {0};
    mach_vm_size_t size = 0;
    if (got == KERN_SUCCESS) {
        got = mach_vm_read_overwrite(task, address, sizeof text, (mach_vm_address_t)text, &size);
    }
    int works = got == KERN_SUCCESS && memcmp(text, CANARY, sizeof text) == 0;
    printf("%s=%s\n", how, works ? text : "refused");
    return works;
}

int main(int argc, char *argv[]) {
    if (argc == 3 && strcmp(argv[1], "hold") == 0) {
        return hold(argv[2]);
    }
    if (argc != 4 || strcmp(argv[1], "read") != 0) {
        return 2;
    }
    int pid = atoi(argv[2]);
    mach_vm_address_t address = strtoull(argv[3], NULL, 10);
    mach_port_t task = MACH_PORT_NULL;
    kern_return_t got = task_for_pid(mach_task_self(), pid, &task);
    int works = show("control", got, task, address);
    task = MACH_PORT_NULL;
    got = task_read_for_pid(mach_task_self(), pid, &task);
    works |= show("read", got, task, address);
    return works ? 0 : 1;
}
