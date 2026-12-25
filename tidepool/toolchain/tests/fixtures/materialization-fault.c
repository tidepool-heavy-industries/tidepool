#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>

/* Both atomic writes and the SQLite VFS sync inside the child's owned tree. */
static int sync_owned(int fd, const char *call) {
    int (*real_sync)(int) = dlsym(RTLD_NEXT, call);
    const char *root = getenv("MATERIALIZATION_FAULT_ROOT");
    const char *kind = getenv("MATERIALIZATION_FAULT_KIND");
    char descriptor[64], path[4096];
    struct stat metadata;
    snprintf(descriptor, sizeof(descriptor), "/proc/self/fd/%d", fd);
    ssize_t length = readlink(descriptor, path, sizeof(path) - 1);
    if (root && kind && length >= 0 && !fstat(fd, &metadata)) {
        path[length] = 0;
        size_t root_length = strlen(root);
        if (!strncmp(path, root, root_length) &&
            (path[root_length] == 0 || path[root_length] == '/')) {
            const char *database = getenv("MATERIALIZATION_FAULT_DATABASE");
            if (database && !strcmp(path, database)) {
                if (!strcmp(kind, "database-crash")) {
                    /* Database pages are on disk but the rollback journal is still hot. */
                    if (!real_sync(fd)) _exit(86);
                    return -1;
                }
                if (!strcmp(kind, "database-fail")) {
                    errno = EIO;
                    return -1;
                }
            }
            const char *log = getenv("MATERIALIZATION_FAULT_LOG");
            int output = syscall(SYS_openat, AT_FDCWD, log,
                                 O_WRONLY | O_CREAT | O_APPEND, 0600);
            if (output >= 0) {
                const char *entry = S_ISDIR(metadata.st_mode) ? "directory\n" : "file\n";
                syscall(SYS_write, output, entry, strlen(entry));
                syscall(SYS_close, output);
            }
            if ((!strcmp(kind, "file") && S_ISREG(metadata.st_mode)) ||
                (!strcmp(kind, "directory") && S_ISDIR(metadata.st_mode))) {
                errno = EIO;
                return -1;
            }
        }
    }
    return real_sync(fd);
}

int fsync(int fd) { return sync_owned(fd, "fsync"); }
int fdatasync(int fd) { return sync_owned(fd, "fdatasync"); }
