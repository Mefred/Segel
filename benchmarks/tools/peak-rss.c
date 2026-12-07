#define _GNU_SOURCE
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/ptrace.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

static void fail(const char *operation) {
    perror(operation);
    exit(1);
}

static int wait_for(pid_t child) {
    int status;
    while (waitpid(child, &status, 0) < 0) {
        if (errno != EINTR) fail("waitpid");
    }
    return status;
}

static long peak_rss(pid_t child) {
    char path[64], line[256];
    snprintf(path, sizeof(path), "/proc/%ld/status", (long)child);
    FILE *status = fopen(path, "r");
    if (!status) fail("open tracee status");
    long kib;
    while (fgets(line, sizeof(line), status)) {
        if (sscanf(line, "VmHWM: %ld kB", &kib) == 1) {
            fclose(status);
            return kib;
        }
    }
    fclose(status);
    fputs("missing VmHWM at tracee exit\n", stderr);
    exit(1);
}

int main(int argc, char **argv) {
    if (argc < 2) {
        fputs("usage: peak-rss EXECUTABLE [ARG ...]\n", stderr);
        return 1;
    }
    pid_t child = fork();
    if (child < 0) fail("fork");
    if (child == 0) {
        if (dup2(STDERR_FILENO, STDOUT_FILENO) < 0) fail("move program stdout");
        if (ptrace(PTRACE_TRACEME, 0, NULL, NULL) < 0) fail("trace program");
        execv(argv[1], argv + 1);
        fail("execve");
    }

    int status = wait_for(child);
    if (!WIFSTOPPED(status) || WSTOPSIG(status) != SIGTRAP) {
        fputs("program did not stop after exec\n", stderr);
        return 1;
    }
    if (ptrace(PTRACE_SETOPTIONS, child, NULL, PTRACE_O_TRACEEXIT | PTRACE_O_EXITKILL) < 0) {
        fail("set trace options");
    }
    long peak = -1;
    int signal = 0;
    for (;;) {
        if (ptrace(PTRACE_CONT, child, NULL, signal) < 0) fail("resume program");
        status = wait_for(child);
        if (!WIFSTOPPED(status)) break;
        if (status >> 16 == PTRACE_EVENT_EXIT) {
            peak = peak_rss(child);
            signal = 0;
        } else {
            signal = WSTOPSIG(status);
        }
    }
    if (!WIFEXITED(status) || WEXITSTATUS(status) != 0 || peak < 0) {
        fprintf(stderr, "program failed during RSS measurement (wait status %d)\n", status);
        return 1;
    }
    printf("%ld\n", peak);
    return 0;
}
