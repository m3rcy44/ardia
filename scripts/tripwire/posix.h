#ifndef ARDIA_TRIPWIRE_POSIX_H
#define ARDIA_TRIPWIRE_POSIX_H

#include "recorder.h"

#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <pthread.h>
#include <semaphore.h>
#include <signal.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static void note(enum tripwire_kind kind, const char *call, const char *target) {
  int saved = errno;
  tripwire_note(kind, call, target);
  errno = saved;
}

static void describe_socket(int fd, char *into, size_t room) {
  union {
    struct sockaddr any;
    struct sockaddr_un local;
    struct sockaddr_in inet;
    struct sockaddr_in6 inet6;
    char bytes[256];
  } peer;
  socklen_t length = sizeof peer;
  memset(&peer, 0, sizeof peer);
  if (fd_peer(fd, &peer.any, &length) < 0) {
    snprintf(into, room, "socket:unconnected");
  } else if (peer.any.sa_family == AF_UNIX) {
    const char *path = peer.local.sun_path;
    if (length <= offsetof(struct sockaddr_un, sun_path) || (!path[0] && !path[1])) snprintf(into, room, "socket:pair");
    else snprintf(into, room, "socket:%s%.100s", *path ? "" : "@", *path ? path : path + 1);
  } else if (peer.any.sa_family == AF_INET || peer.any.sa_family == AF_INET6) {
    snprintf(into, room, "socket:inet");
  } else {
    snprintf(into, room, "socket:family-%d", peer.any.sa_family);
  }
}

static void describe(int fd, char *into, size_t room) {
  if (S_ISSOCK(fd_type(fd))) describe_socket(fd, into, room);
  else fd_path(fd, into, room);
  if (!*into) snprintf(into, room, "closed");
}

static void note_fd(const char *call, int fd, int dont_wait) {
  char target[TRIPWIRE_TARGET_BYTES];
  if (fd < 0 || fd == STDOUT_FILENO || fd == STDERR_FILENO) return;
  mode_t type = fd_type(fd);
  int regular = S_ISREG(type) || S_ISDIR(type) || S_ISBLK(type);
  if (!regular && !S_ISSOCK(type) && !S_ISFIFO(type)) return;
  if (!regular && (dont_wait || !fd_blocks(fd))) return;
  describe(fd, target, sizeof target);
  note(regular ? TRIPWIRE_FILE : S_ISSOCK(type) ? TRIPWIRE_SOCKET : TRIPWIRE_PIPE, call, target);
}

static void note_flush(const char *call, int fd) {
  char target[TRIPWIRE_TARGET_BYTES];
  describe(fd, target, sizeof target);
  note(TRIPWIRE_FLUSH, call, target);
}

static void note_at(const char *call, int folder, const char *path) {
  char target[TRIPWIRE_TARGET_BYTES];
  if (!path || !*path) {
    note_fd(call, folder, 0);
    return;
  }
  if (*path == '/' || folder == AT_FDCWD) {
    note(TRIPWIRE_FILE, call, path);
    return;
  }
  describe(folder, target, sizeof target);
  size_t used = strnlen(target, sizeof target - 1);
  snprintf(target + used, sizeof target - used, "/%s", path);
  note(TRIPWIRE_FILE, call, target);
}

static int has_word(const char *words, const char *word) {
  size_t length = strlen(word);
  for (const char *at = strstr(words, word); at; at = strstr(at + 1, word)) {
    if ((at == words || at[-1] == ' ') && (at[length] == 0 || at[length] == ' ')) return 1;
  }
  return 0;
}

static void note_poll(const char *call, const struct pollfd *polled, nfds_t count) {
  static const char more[] = " +more";
  char target[TRIPWIRE_TARGET_BYTES] = "";
  char one[TRIPWIRE_TARGET_BYTES];
  size_t used = 0;
  int cut = 0;
  for (int sockets = 1; sockets >= 0; sockets -= 1) {
    for (nfds_t index = 0; index < count; index += 1) {
      if (polled[index].fd < 0) continue;
      describe(polled[index].fd, one, sizeof one);
      if ((strncmp(one, "socket:", 7) == 0) != sockets || has_word(target, one)) continue;
      size_t length = strlen(one) + (used ? 1 : 0);
      if (used + length + sizeof more > sizeof target) {
        cut = 1;
        continue;
      }
      snprintf(target + used, sizeof target - used, "%s%s", used ? " " : "", one);
      used += length;
    }
  }
  if (cut) snprintf(target + used, sizeof target - used, "%s", more);
  note(TRIPWIRE_POLL, call, count ? target : "timer");
}

#define TIMED __attribute__((cleanup(tripwire_finish))) struct tripwire_span span = {0, 0}

#define RECORD(...) \
  do { \
    tripwire_begin(); \
    __VA_ARGS__; \
    tripwire_started(&span); \
  } while (0)

#define HOOK(type, name, parameters, arguments, record) \
  DEFINE(type, name, parameters) { \
    TIMED; \
    if (tripwire_watching()) RECORD(record); \
    return REAL(name) arguments; \
  }

#define PATH_HOOK(type, name, parameters, arguments, path) HOOK(type, name, parameters, arguments, note(TRIPWIRE_FILE, #name, path))
#define AT_HOOK(type, name, parameters, arguments, folder, path) HOOK(type, name, parameters, arguments, note_at(#name, folder, path))
#define FD_HOOK(type, name, parameters, arguments, fd) HOOK(type, name, parameters, arguments, note_fd(#name, fd, 0))

#define OPEN_MODE \
  int mode = 0; \
  if (CREATES(flags)) { \
    va_list rest; \
    va_start(rest, flags); \
    mode = va_arg(rest, int); \
    va_end(rest); \
  }

#define OPEN(name) \
  DEFINE(int, name, (const char *path, int flags, ...)) { \
    OPEN_MODE \
    TIMED; \
    if (tripwire_watching()) RECORD(note(TRIPWIRE_FILE, #name, path)); \
    return REAL(name)(path, flags, mode); \
  }

#define OPENAT(name) \
  DEFINE(int, name, (int folder, const char *path, int flags, ...)) { \
    OPEN_MODE \
    TIMED; \
    if (tripwire_watching()) RECORD(note_at(#name, folder, path)); \
    return REAL(name)(folder, path, flags, mode); \
  }

OPEN(open)
OPENAT(openat)


PATH_HOOK(int, creat, (const char *path, mode_t mode), (path, mode), path)
PATH_HOOK(FILE *, fopen, (const char *path, const char *mode), (path, mode), path)
PATH_HOOK(DIR *, opendir, (const char *path), (path), path)
PATH_HOOK(int, stat, (const char *path, struct stat *into), (path, into), path)
PATH_HOOK(int, lstat, (const char *path, struct stat *into), (path, into), path)
AT_HOOK(int, fstatat, (int folder, const char *path, struct stat *into, int flags), (folder, path, into, flags), folder, path)
PATH_HOOK(int, access, (const char *path, int mode), (path, mode), path)
AT_HOOK(int, faccessat, (int folder, const char *path, int mode, int flags), (folder, path, mode, flags), folder, path)
PATH_HOOK(int, statfs, (const char *path, struct statfs *into), (path, into), path)
PATH_HOOK(int, statvfs, (const char *path, struct statvfs *into), (path, into), path)
PATH_HOOK(ssize_t, readlink, (const char *path, char *into, size_t bytes), (path, into, bytes), path)
AT_HOOK(ssize_t, readlinkat, (int folder, const char *path, char *into, size_t bytes), (folder, path, into, bytes), folder, path)
PATH_HOOK(char *, realpath, (const char *path, char *into), (path, into), path)
PATH_HOOK(int, unlink, (const char *path), (path), path)
AT_HOOK(int, unlinkat, (int folder, const char *path, int flags), (folder, path, flags), folder, path)
PATH_HOOK(int, remove, (const char *path), (path), path)
PATH_HOOK(int, rmdir, (const char *path), (path), path)
PATH_HOOK(int, mkdir, (const char *path, mode_t mode), (path, mode), path)
AT_HOOK(int, mkdirat, (int folder, const char *path, mode_t mode), (folder, path, mode), folder, path)
PATH_HOOK(int, rename, (const char *from, const char *to), (from, to), to)
AT_HOOK(int, renameat, (int from_folder, const char *from, int folder, const char *to), (from_folder, from, folder, to), folder, to)
PATH_HOOK(int, link, (const char *from, const char *to), (from, to), to)
PATH_HOOK(int, symlink, (const char *from, const char *to), (from, to), to)
PATH_HOOK(int, chmod, (const char *path, mode_t mode), (path, mode), path)
PATH_HOOK(int, truncate, (const char *path, off_t length), (path, length), path)
PATH_HOOK(int, mkstemp, (char *path), (path), path)
PATH_HOOK(char *, mkdtemp, (char *path), (path), path)
FD_HOOK(int, fstat, (int fd, struct stat *into), (fd, into), fd)
FD_HOOK(int, fstatfs, (int fd, struct statfs *into), (fd, into), fd)
FD_HOOK(int, fstatvfs, (int fd, struct statvfs *into), (fd, into), fd)
FD_HOOK(int, fchmod, (int fd, mode_t mode), (fd, mode), fd)
PATH_HOOK(int, chown, (const char *path, uid_t owner, gid_t group), (path, owner, group), path)
PATH_HOOK(int, lchown, (const char *path, uid_t owner, gid_t group), (path, owner, group), path)
AT_HOOK(int, fchmodat, (int folder, const char *path, mode_t mode, int flags), (folder, path, mode, flags), folder, path)
AT_HOOK(int, utimensat, (int folder, const char *path, const struct timespec times[2], int flags), (folder, path, times, flags), folder, path)
FD_HOOK(ssize_t, preadv, (int fd, const struct iovec *parts, int count, off_t at), (fd, parts, count, at), fd)
FD_HOOK(ssize_t, pwritev, (int fd, const struct iovec *parts, int count, off_t at), (fd, parts, count, at), fd)
FD_HOOK(int, fchown, (int fd, uid_t owner, gid_t group), (fd, owner, group), fd)
FD_HOOK(int, futimens, (int fd, const struct timespec times[2]), (fd, times), fd)
PATH_HOOK(int, utimes, (const char *path, const struct timeval times[2]), (path, times), path)
AT_HOOK(int, linkat, (int from_folder, const char *from, int folder, const char *to, int flags), (from_folder, from, folder, to, flags), folder, to)
AT_HOOK(int, symlinkat, (const char *to, int folder, const char *path), (to, folder, path), folder, path)
HOOK(struct dirent *, readdir, (DIR *folder), (folder), note_fd("readdir", dirfd(folder), 0))
FD_HOOK(int, ftruncate, (int fd, off_t length), (fd, length), fd)
FD_HOOK(ssize_t, read, (int fd, void *into, size_t bytes), (fd, into, bytes), fd)
FD_HOOK(ssize_t, pread, (int fd, void *into, size_t bytes, off_t at), (fd, into, bytes, at), fd)
FD_HOOK(ssize_t, readv, (int fd, const struct iovec *parts, int count), (fd, parts, count), fd)
FD_HOOK(ssize_t, write, (int fd, const void *from, size_t bytes), (fd, from, bytes), fd)
FD_HOOK(ssize_t, pwrite, (int fd, const void *from, size_t bytes, off_t at), (fd, from, bytes, at), fd)
FD_HOOK(ssize_t, writev, (int fd, const struct iovec *parts, int count), (fd, parts, count), fd)
HOOK(int, flock, (int fd, int operation), (fd, operation), if (!(operation & (LOCK_NB | LOCK_UN))) note_fd("flock", fd, 0))
HOOK(int, fsync, (int fd), (fd), note_flush("fsync", fd))
HOOK(int, msync, (void *at, size_t bytes, int flags), (at, bytes, flags), if (flags & MS_SYNC) note(TRIPWIRE_FLUSH, "msync", ""))

DEFINE(int, dlclose, (void *library)) {
  int result = REAL(dlclose)(library);
  tripwire_unloaded();
  return result;
}

DEFINE(void, sync, (void)) {
  TIMED;
  if (tripwire_watching()) RECORD(note(TRIPWIRE_FLUSH, "sync", ""));
  REAL(sync)();
}

DEFINE(int, connect, (int fd, const struct sockaddr *to, socklen_t length)) {
  TIMED;
  if (tripwire_watching() && to && fd_blocks(fd)) {
    char target[TRIPWIRE_TARGET_BYTES] = "socket:inet";
    if (to->sa_family == AF_UNIX) {
      const char *path = ((const struct sockaddr_un *)to)->sun_path;
      snprintf(target, sizeof target, "socket:%s%.100s", *path ? "" : "@", *path ? path : path + 1);
    }
    RECORD(note(TRIPWIRE_SOCKET, "connect", target));
  }
  return REAL(connect)(fd, to, length);
}

HOOK(ssize_t, recvfrom, (int fd, void *restrict into, size_t bytes, int flags, struct sockaddr *restrict from, socklen_t *restrict length), (fd, into, bytes, flags, from, length), note_fd("recvfrom", fd, flags & MSG_DONTWAIT))
HOOK(ssize_t, recvmsg, (int fd, struct msghdr *message, int flags), (fd, message, flags), note_fd("recvmsg", fd, flags & MSG_DONTWAIT))
HOOK(ssize_t, sendto, (int fd, const void *from, size_t bytes, int flags, const struct sockaddr *to, socklen_t length), (fd, from, bytes, flags, to, length), note_fd("sendto", fd, flags & MSG_DONTWAIT))
HOOK(ssize_t, sendmsg, (int fd, const struct msghdr *message, int flags), (fd, message, flags), note_fd("sendmsg", fd, flags & MSG_DONTWAIT))
FD_HOOK(int, accept, (int fd, struct sockaddr *restrict from, socklen_t *restrict length), (fd, from, length), fd)
HOOK(int, getaddrinfo, (const char *restrict host, const char *restrict service, const struct addrinfo *restrict hints, struct addrinfo **restrict found), (host, service, hints, found), note(TRIPWIRE_DNS, "getaddrinfo", ""))

HOOK(int, poll, (struct pollfd *polled, nfds_t count, int timeout), (polled, count, timeout), if (timeout) note_poll("poll", polled, count))
HOOK(int, select, (int count, fd_set *restrict readable, fd_set *restrict writable, fd_set *restrict failed, struct timeval *restrict timeout), (count, readable, writable, failed, timeout), if (!timeout || timeout->tv_sec || timeout->tv_usec) note(TRIPWIRE_POLL, "select", ""))

HOOK(int, pthread_cond_wait, (pthread_cond_t *restrict condition, pthread_mutex_t *restrict mutex), (condition, mutex), note(TRIPWIRE_CONDITION, "pthread_cond_wait", ""))
HOOK(int, pthread_cond_timedwait, (pthread_cond_t *restrict condition, pthread_mutex_t *restrict mutex, const struct timespec *restrict until), (condition, mutex, until), note(TRIPWIRE_CONDITION, "pthread_cond_timedwait", ""))
HOOK(int, pthread_join, (pthread_t thread, void **result), (thread, result), note(TRIPWIRE_JOIN, "pthread_join", ""))
HOOK(int, sem_wait, (sem_t *semaphore), (semaphore), note(TRIPWIRE_SEMAPHORE, "sem_wait", ""))

DEFINE(int, pthread_mutex_lock, (pthread_mutex_t *mutex)) {
  if (!tripwire_watching()) return REAL(pthread_mutex_lock)(mutex);
  int result = pthread_mutex_trylock(mutex);
  if (result != EBUSY) return result;
  TIMED;
  RECORD(note(TRIPWIRE_LOCK, "pthread_mutex_lock", "contended"));
  return REAL(pthread_mutex_lock)(mutex);
}

HOOK(int, nanosleep, (const struct timespec *wanted, struct timespec *left), (wanted, left), note(TRIPWIRE_SLEEP, "nanosleep", ""))
HOOK(int, usleep, (useconds_t wanted), (wanted), note(TRIPWIRE_SLEEP, "usleep", ""))
HOOK(unsigned, sleep, (unsigned wanted), (wanted), note(TRIPWIRE_SLEEP, "sleep", ""))

HOOK(pid_t, fork, (void), (), note(TRIPWIRE_PROCESS, "fork", ""))
HOOK(int, posix_spawn, (pid_t *restrict child, const char *restrict path, const posix_spawn_file_actions_t *actions, const posix_spawnattr_t *restrict attributes, char *const arguments[restrict], char *const environment[restrict]), (child, path, actions, attributes, arguments, environment), note(TRIPWIRE_PROCESS, "posix_spawn", path))
HOOK(int, posix_spawnp, (pid_t *restrict child, const char *restrict path, const posix_spawn_file_actions_t *actions, const posix_spawnattr_t *restrict attributes, char *const arguments[restrict], char *const environment[restrict]), (child, path, actions, attributes, arguments, environment), note(TRIPWIRE_PROCESS, "posix_spawnp", path))
HOOK(int, system, (const char *command), (command), note(TRIPWIRE_PROCESS, "system", command))
HOOK(FILE *, popen, (const char *command, const char *mode), (command, mode), note(TRIPWIRE_PROCESS, "popen", command))
HOOK(pid_t, waitpid, (pid_t child, int *status, int flags), (child, status, flags), if (!(flags & WNOHANG)) note(TRIPWIRE_PROCESS, "waitpid", ""))
HOOK(int, waitid, (idtype_t type, id_t id, siginfo_t *into, int flags), (type, id, into, flags), if (!(flags & WNOHANG)) note(TRIPWIRE_PROCESS, "waitid", ""))

#endif
