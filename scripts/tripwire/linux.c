#define _GNU_SOURCE
#include "recorder.h"

#include <arpa/inet.h>
#include <dirent.h>
#include <dlfcn.h>
#include <elf.h>
#include <errno.h>
#include <fcntl.h>
#include <link.h>
#include <linux/futex.h>
#include <netdb.h>
#include <poll.h>
#include <pthread.h>
#include <semaphore.h>
#include <signal.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/select.h>
#include <sys/sendfile.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/statfs.h>
#include <sys/statvfs.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <unwind.h>

#define SCAN_WORDS 16384
#define SCAN_FRAMES 64

#if defined(__x86_64__)
#define COND_VERSION "GLIBC_2.3.2"
#else
#define COND_VERSION "GLIBC_2.17"
#endif

extern void *__libc_stack_end;

static long raw5(long number, long a, long b, long c, long d, long e) {
#if defined(__x86_64__)
  register long r10 __asm__("r10") = d;
  register long r8 __asm__("r8") = e;
  long result;
  __asm__ volatile("syscall" : "=a"(result) : "a"(number), "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8) : "rcx", "r11", "memory");
  return result;
#elif defined(__aarch64__)
  register long x8 __asm__("x8") = number;
  register long x0 __asm__("x0") = a;
  register long x1 __asm__("x1") = b;
  register long x2 __asm__("x2") = c;
  register long x3 __asm__("x3") = d;
  register long x4 __asm__("x4") = e;
  __asm__ volatile("svc 0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4) : "memory");
  return x0;
#endif
}

static long raw(long number, long a, long b, long c, long d) { return raw5(number, a, b, c, d, 0); }

static uint64_t this_thread(void) { return (uint64_t)raw(SYS_gettid, 0, 0, 0, 0); }

static uint64_t this_moment(void) {
  struct timespec now;
  raw(SYS_clock_gettime, CLOCK_MONOTONIC, (long)&now, 0, 0);
  return (uint64_t)now.tv_sec * 1000000000u + (uint64_t)now.tv_nsec;
}

static uint64_t this_process(void) { return (uint64_t)raw(SYS_getpid, 0, 0, 0, 0); }

static struct tripwire_table *map_table(const char *path, size_t bytes) {
  long fd = raw(SYS_openat, AT_FDCWD, (long)path, O_RDWR | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
  if (fd < 0) return NULL;
  void *mapped = MAP_FAILED;
  if (raw(SYS_ftruncate, fd, (long)bytes, 0, 0) == 0) mapped = mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, (int)fd, 0);
  raw(SYS_close, fd, 0, 0, 0);
  return mapped == MAP_FAILED ? NULL : mapped;
}

struct module_search {
  uintptr_t address;
  struct tripwire_module *into;
};

static void read_build_id(const struct dl_phdr_info *info, struct tripwire_module *module) {
  for (int index = 0; index < info->dlpi_phnum; index += 1) {
    const ElfW(Phdr) *header = &info->dlpi_phdr[index];
    if (header->p_type != PT_NOTE) continue;
    const char *at = (const char *)(info->dlpi_addr + header->p_vaddr);
    const char *end = at + header->p_memsz;
    while (at + sizeof(ElfW(Nhdr)) <= end) {
      const ElfW(Nhdr) *note = (const ElfW(Nhdr) *)at;
      const char *name = at + sizeof *note;
      const char *body = name + ((note->n_namesz + 3) & ~3u);
      if (note->n_type == NT_GNU_BUILD_ID && note->n_namesz == 4 && !memcmp(name, "GNU", 4)) {
        module->id_length = note->n_descsz < TRIPWIRE_ID_BYTES ? note->n_descsz : TRIPWIRE_ID_BYTES;
        memcpy(module->id, body, module->id_length);
        return;
      }
      at = body + ((note->n_descsz + 3) & ~3u);
    }
  }
}

static int fill_module(struct dl_phdr_info *info, size_t size, void *context) {
  (void)size;
  const struct module_search *search = context;
  struct tripwire_module *module = search->into;
  uint64_t start = UINT64_MAX, end = 0;
  for (int index = 0; index < info->dlpi_phnum; index += 1) {
    const ElfW(Phdr) *header = &info->dlpi_phdr[index];
    if (header->p_type != PT_LOAD || !(header->p_flags & PF_X)) continue;
    uint64_t from = info->dlpi_addr + header->p_vaddr;
    if (from < start) start = from;
    if (from + header->p_memsz > end) end = from + header->p_memsz;
  }
  if (search->address < start || search->address >= end) return 0;
  module->start = start;
  module->end = end;
  module->bias = info->dlpi_addr;
  if (info->dlpi_name && *info->dlpi_name) {
    snprintf(module->path, sizeof module->path, "%s", info->dlpi_name);
  } else {
    long length = raw(SYS_readlinkat, AT_FDCWD, (long)"/proc/self/exe", (long)module->path, sizeof module->path - 1);
    module->path[length > 0 ? length : 0] = 0;
  }
  read_build_id(info, module);
  return 1;
}

static int find_module(uintptr_t address, struct tripwire_module *into) {
  struct module_search search = {address, into};
  return dl_iterate_phdr(fill_module, &search);
}

struct stack_walk {
  uintptr_t *into;
  uint32_t count;
  uint32_t room;
  uint32_t skip;
  uintptr_t frame;
};

static _Unwind_Reason_Code add_frame(struct _Unwind_Context *context, void *argument) {
  struct stack_walk *walk = argument;
  uintptr_t address = _Unwind_GetIP(context);
  if (!address) return _URC_END_OF_STACK;
  walk->frame = _Unwind_GetCFA(context);
  if (walk->skip) {
    walk->skip -= 1;
    return _URC_NO_REASON;
  }
  if (walk->count >= walk->room) return _URC_END_OF_STACK;
  walk->into[walk->count] = address;
  walk->count += 1;
  return _URC_NO_REASON;
}

struct code_range {
  uintptr_t start;
  uintptr_t end;
};

static atomic_int code_changed;
static struct code_range code_ranges[TRIPWIRE_MAX_MODULES];
static uint32_t code_range_count;

static int add_code_range(struct dl_phdr_info *info, size_t size, void *context) {
  (void)size;
  (void)context;
  for (int index = 0; index < info->dlpi_phnum && code_range_count < TRIPWIRE_MAX_MODULES; index += 1) {
    const ElfW(Phdr) *header = &info->dlpi_phdr[index];
    if (header->p_type != PT_LOAD || !(header->p_flags & PF_X)) continue;
    code_ranges[code_range_count].start = info->dlpi_addr + header->p_vaddr;
    code_ranges[code_range_count].end = info->dlpi_addr + header->p_vaddr + header->p_memsz;
    code_range_count += 1;
  }
  return 0;
}

static int follows_call(uintptr_t address) {
#if defined(__x86_64__)
  for (uint32_t index = 0; index < code_range_count; index += 1) {
    if (address < code_ranges[index].start + 8 || address >= code_ranges[index].end) continue;
    const uint8_t *at = (const uint8_t *)address;
    if (at[-5] == 0xe8) return 1;
    for (int length = 2; length <= 7; length += 1) {
      if (at[-length] == 0xff && (at[-length + 1] & 0x38) == 0x10) return 1;
    }
    return 0;
  }
#else
  (void)address;
#endif
  return 0;
}

static uint32_t backtrace_here(uintptr_t *into, uint32_t room, uint32_t *unwound) {
  struct stack_walk walk = {into, 0, room, 2, 0};
  _Unwind_Backtrace(add_frame, &walk);
  *unwound = walk.count;
  uintptr_t top = (uintptr_t)__libc_stack_end;
  if (this_thread() != this_process() || walk.frame >= top || top - walk.frame > (64u << 20)) return walk.count;
  if (atomic_exchange(&code_changed, 0)) code_range_count = 0;
  if (!code_range_count) dl_iterate_phdr(add_code_range, NULL);
  uint32_t found = 0;
  const uintptr_t *word = (const uintptr_t *)(walk.frame & ~(uintptr_t)7);
  for (uint32_t index = 0; index < SCAN_WORDS && (uintptr_t)(word + index) < top; index += 1) {
    if (walk.count >= room || found >= SCAN_FRAMES) break;
    if (!follows_call(word[index])) continue;
    into[walk.count] = word[index];
    walk.count += 1;
    found += 1;
  }
  return walk.count;
}

static void code_unloaded(void) { atomic_store(&code_changed, 1); }

static const struct tripwire_platform linux_calls = {
  .now = this_moment,
  .thread = this_thread,
  .process = this_process,
  .module = find_module,
  .backtrace = backtrace_here,
  .map = map_table,
  .unloaded = code_unloaded,
};

static int child_program(void) {
  static char line[65536];
  long fd = raw(SYS_openat, AT_FDCWD, (long)"/proc/self/cmdline", O_RDONLY | O_CLOEXEC, 0);
  if (fd < 0) return 0;
  long length = raw(SYS_read, fd, (long)line, sizeof line - 1, 0);
  raw(SYS_close, fd, 0, 0, 0);
  for (long at = 0; at < length; at += (long)strnlen(line + at, (size_t)(length - at)) + 1) {
    if (!strncmp(line + at, "--type=", 7)) return 1;
  }
  return 0;
}

__attribute__((constructor)) static void start(void) {
  const char *folder = getenv("ARDIA_TRIPWIRE_DIR");
  const char *threads = getenv("ARDIA_TRIPWIRE_THREADS");
  const char *only = getenv("ARDIA_TRIPWIRE_PROGRAM");
  char program[TRIPWIRE_PATH_BYTES];
  if (!folder || !*folder || child_program()) return;
  long length = raw(SYS_readlinkat, AT_FDCWD, (long)"/proc/self/exe", (long)program, sizeof program - 1);
  if (length <= 0) return;
  program[length] = 0;
  const char *name = strrchr(program, '/');
  if (only && *only && strcmp(name ? name + 1 : program, only)) return;
  tripwire_start(&linux_calls, folder, program, threads && !strcmp(threads, "all"));
}

static void *find(const char *name) {
  void *found = NULL;
  if (!strncmp(name, "pthread_cond_", 13) && strcmp(name, "pthread_cond_clockwait")) found = dlvsym(RTLD_NEXT, name, COND_VERSION);
  if (!found) found = dlsym(RTLD_NEXT, name);
  if (!found) {
    static const char lost[] = "tripwire: this C library lacks a function the program calls\n";
    raw(SYS_write, 2, (long)lost, sizeof lost - 1, 0);
    abort();
  }
  return found;
}

#define EXPORT __attribute__((visibility("default")))
#define CREATES(flags) (((flags) & O_CREAT) || ((flags) & O_TMPFILE) == O_TMPFILE)
#ifndef FUTEX_LOCK_PI2
#define FUTEX_LOCK_PI2 13
#endif

#define DEFINE(type, name, parameters) \
  static type(*real_##name(void)) parameters { \
    static type(*found) parameters; \
    if (!found) found = (type(*) parameters)find(#name); \
    return found; \
  } \
  EXPORT type name parameters

#define REAL(name) real_##name()

static mode_t fd_type(int fd) {
  struct statx info;
  return raw5(SYS_statx, fd, (long)"", AT_EMPTY_PATH | AT_STATX_DONT_SYNC, STATX_TYPE, (long)&info) ? 0 : info.stx_mode & S_IFMT;
}

static int fd_blocks(int fd) { return !(raw(SYS_fcntl, fd, F_GETFL, 0, 0) & O_NONBLOCK); }

static int fd_peer(int fd, struct sockaddr *into, socklen_t *length) { return (int)raw(SYS_getpeername, fd, (long)into, (long)length, 0); }

static void fd_path(int fd, char *into, size_t room) {
  char link[40];
  snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
  long length = raw(SYS_readlinkat, AT_FDCWD, (long)link, (long)into, (long)room - 1);
  into[length > 0 ? length : 0] = 0;
}

#include "posix.h"

OPEN(open64)
OPENAT(openat64)
int __open_2(const char *path, int flags);
int __open64_2(const char *path, int flags);
ssize_t __read_chk(int fd, void *into, size_t bytes, size_t room);
ssize_t __pread_chk(int fd, void *into, size_t bytes, off_t at, size_t room);
ssize_t __pread64_chk(int fd, void *into, size_t bytes, off64_t at, size_t room);
ssize_t __recv_chk(int fd, void *into, size_t bytes, size_t room, int flags);
int __poll_chk(struct pollfd *polled, nfds_t count, int timeout, size_t room);
char *__realpath_chk(const char *path, char *into, size_t room);
ssize_t __readlink_chk(const char *path, char *into, size_t bytes, size_t room);
PATH_HOOK(int, __open_2, (const char *path, int flags), (path, flags), path)
PATH_HOOK(int, __open64_2, (const char *path, int flags), (path, flags), path)
PATH_HOOK(FILE *, fopen64, (const char *path, const char *mode), (path, mode), path)
PATH_HOOK(int, stat64, (const char *path, struct stat64 *into), (path, into), path)
PATH_HOOK(int, lstat64, (const char *path, struct stat64 *into), (path, into), path)
AT_HOOK(int, fstatat64, (int folder, const char *path, struct stat64 *into, int flags), (folder, path, into, flags), folder, path)
#define STAT_BEFORE_GLIBC_2_33(size) \
  int __xstat##size(int version, const char *path, struct stat##size *into); \
  int __lxstat##size(int version, const char *path, struct stat##size *into); \
  int __fxstat##size(int version, int fd, struct stat##size *into); \
  int __fxstatat##size(int version, int folder, const char *path, struct stat##size *into, int flags); \
  HOOK(int, __xstat##size, (int version, const char *path, struct stat##size *into), (version, path, into), note(TRIPWIRE_FILE, "stat" #size, path)) \
  HOOK(int, __lxstat##size, (int version, const char *path, struct stat##size *into), (version, path, into), note(TRIPWIRE_FILE, "lstat" #size, path)) \
  HOOK(int, __fxstat##size, (int version, int fd, struct stat##size *into), (version, fd, into), note_fd("fstat" #size, fd, 0)) \
  HOOK(int, __fxstatat##size, (int version, int folder, const char *path, struct stat##size *into, int flags), (version, folder, path, into, flags), note_at("fstatat" #size, folder, path))
STAT_BEFORE_GLIBC_2_33()
STAT_BEFORE_GLIBC_2_33(64)
AT_HOOK(int, statx, (int folder, const char *restrict path, int flags, unsigned mask, struct statx *restrict into), (folder, path, flags, mask, into), folder, path)
FD_HOOK(int, fstat64, (int fd, struct stat64 *into), (fd, into), fd)
FD_HOOK(int, fstatfs64, (int fd, struct statfs64 *into), (fd, into), fd)
FD_HOOK(int, fstatvfs64, (int fd, struct statvfs64 *into), (fd, into), fd)
HOOK(struct dirent64 *, readdir64, (DIR *folder), (folder), note_fd("readdir64", dirfd(folder), 0))
PATH_HOOK(int, statfs64, (const char *path, struct statfs64 *into), (path, into), path)
PATH_HOOK(int, statvfs64, (const char *path, struct statvfs64 *into), (path, into), path)
PATH_HOOK(ssize_t, __readlink_chk, (const char *path, char *into, size_t bytes, size_t room), (path, into, bytes, room), path)
PATH_HOOK(char *, __realpath_chk, (const char *path, char *into, size_t room), (path, into, room), path)
AT_HOOK(int, renameat2, (int from_folder, const char *from, int folder, const char *to, unsigned flags), (from_folder, from, folder, to, flags), folder, to)
PATH_HOOK(int, mkostemp, (char *path, int flags), (path, flags), path)
FD_HOOK(int, ftruncate64, (int fd, off64_t length), (fd, length), fd)
FD_HOOK(int, fallocate, (int fd, int mode, off_t at, off_t length), (fd, mode, at, length), fd)
FD_HOOK(int, posix_fallocate, (int fd, off_t at, off_t length), (fd, at, length), fd)
FD_HOOK(int, posix_fallocate64, (int fd, off64_t at, off64_t length), (fd, at, length), fd)
FD_HOOK(ssize_t, __read_chk, (int fd, void *into, size_t bytes, size_t room), (fd, into, bytes, room), fd)
FD_HOOK(ssize_t, pread64, (int fd, void *into, size_t bytes, off64_t at), (fd, into, bytes, at), fd)
FD_HOOK(ssize_t, __pread_chk, (int fd, void *into, size_t bytes, off_t at, size_t room), (fd, into, bytes, at, room), fd)
FD_HOOK(ssize_t, __pread64_chk, (int fd, void *into, size_t bytes, off64_t at, size_t room), (fd, into, bytes, at, room), fd)
FD_HOOK(ssize_t, pwrite64, (int fd, const void *from, size_t bytes, off64_t at), (fd, from, bytes, at), fd)
FD_HOOK(ssize_t, copy_file_range, (int from, off64_t *from_at, int to, off64_t *to_at, size_t bytes, unsigned flags), (from, from_at, to, to_at, bytes, flags), from)

static int blocking_end(int from, int to, unsigned flags) {
  int ends[] = {from, to};
  for (int index = 0; index < 2; index += 1) {
    mode_t type = fd_type(ends[index]);
    int pipe_waits = !(flags & SPLICE_F_NONBLOCK);
    if (S_ISREG(type) || S_ISBLK(type) || (fd_blocks(ends[index]) && (!S_ISFIFO(type) || pipe_waits))) return ends[index];
  }
  return -1;
}

HOOK(ssize_t, splice, (int from, off64_t *from_at, int to, off64_t *to_at, size_t bytes, unsigned flags), (from, from_at, to, to_at, bytes, flags), note_fd("splice", blocking_end(from, to, flags), 0))
int pidfd_spawnp(int *restrict child, const char *restrict path, const posix_spawn_file_actions_t *restrict actions, const posix_spawnattr_t *restrict attributes, char *const arguments[restrict], char *const environment[restrict]);
HOOK(int, pidfd_spawnp, (int *restrict child, const char *restrict path, const posix_spawn_file_actions_t *restrict actions, const posix_spawnattr_t *restrict attributes, char *const arguments[restrict], char *const environment[restrict]), (child, path, actions, attributes, arguments, environment), note(TRIPWIRE_PROCESS, "pidfd_spawnp", path))
FD_HOOK(ssize_t, sendfile, (int to, int from, off_t *at, size_t bytes), (to, from, at, bytes), from)
FD_HOOK(ssize_t, sendfile64, (int to, int from, off64_t *at, size_t bytes), (to, from, at, bytes), from)
HOOK(int, fdatasync, (int fd), (fd), note_flush("fdatasync", fd))
HOOK(int, syncfs, (int fd), (fd), note_flush("syncfs", fd))
HOOK(ssize_t, recv, (int fd, void *into, size_t bytes, int flags), (fd, into, bytes, flags), note_fd("recv", fd, flags & MSG_DONTWAIT))
HOOK(ssize_t, send, (int fd, const void *from, size_t bytes, int flags), (fd, from, bytes, flags), note_fd("send", fd, flags & MSG_DONTWAIT))
HOOK(ssize_t, __recv_chk, (int fd, void *into, size_t bytes, size_t room, int flags), (fd, into, bytes, room, flags), note_fd("recv", fd, flags & MSG_DONTWAIT))
FD_HOOK(int, accept4, (int fd, struct sockaddr *restrict from, socklen_t *restrict length, int flags), (fd, from, length, flags), fd)
HOOK(int, __poll_chk, (struct pollfd *polled, nfds_t count, int timeout, size_t room), (polled, count, timeout, room), if (timeout) note_poll("poll", polled, count))
HOOK(int, ppoll, (struct pollfd *polled, nfds_t count, const struct timespec *timeout, const sigset_t *mask), (polled, count, timeout, mask), if (!timeout || timeout->tv_sec || timeout->tv_nsec) note_poll("ppoll", polled, count))
HOOK(int, epoll_wait, (int fd, struct epoll_event *events, int count, int timeout), (fd, events, count, timeout), if (timeout) note(TRIPWIRE_POLL, "epoll_wait", "epoll"))
HOOK(int, epoll_pwait, (int fd, struct epoll_event *events, int count, int timeout, const sigset_t *mask), (fd, events, count, timeout, mask), if (timeout) note(TRIPWIRE_POLL, "epoll_pwait", "epoll"))
HOOK(int, epoll_pwait2, (int fd, struct epoll_event *events, int count, const struct timespec *timeout, const sigset_t *mask), (fd, events, count, timeout, mask), if (!timeout || timeout->tv_sec || timeout->tv_nsec) note(TRIPWIRE_POLL, "epoll_pwait2", "epoll"))
HOOK(int, pthread_cond_clockwait, (pthread_cond_t *restrict condition, pthread_mutex_t *restrict mutex, clockid_t clock, const struct timespec *restrict until), (condition, mutex, clock, until), note(TRIPWIRE_CONDITION, "pthread_cond_clockwait", ""))
HOOK(int, sem_timedwait, (sem_t *restrict semaphore, const struct timespec *restrict until), (semaphore, until), note(TRIPWIRE_SEMAPHORE, "sem_timedwait", ""))
HOOK(int, clock_nanosleep, (clockid_t clock, int flags, const struct timespec *wanted, struct timespec *left), (clock, flags, wanted, left), note(TRIPWIRE_SLEEP, "clock_nanosleep", ""))
DEFINE(void *, dlopen, (const char *path, int flags)) {
  TIMED;
  if (path && !(flags & RTLD_NOLOAD) && tripwire_watching()) RECORD(note(TRIPWIRE_LIBRARY, "dlopen", path));
  atomic_store(&code_changed, 1);
  void *library = REAL(dlopen)(path, flags);
  atomic_store(&code_changed, 1);
  return library;
}

static void note_syscall(long number, const long *a) {
  int operation;
  switch (number) {
    case SYS_futex:
      operation = (int)a[1] & FUTEX_CMD_MASK;
      if (operation == FUTEX_WAIT || operation == FUTEX_WAIT_BITSET) note(TRIPWIRE_LOCK, "futex", a[3] ? "with a limit" : "");
      if (operation == FUTEX_LOCK_PI || operation == FUTEX_LOCK_PI2) note(TRIPWIRE_LOCK, "futex_lock", "");
      return;
    case SYS_openat:
    case SYS_openat2:
    case SYS_statx:
    case SYS_newfstatat:
    case SYS_unlinkat:
    case SYS_faccessat2:
      note_at("syscall", (int)a[0], (const char *)a[1]);
      return;
    case SYS_renameat2:
      note_at("syscall", (int)a[2], (const char *)a[3]);
      return;
    case SYS_fsync:
    case SYS_fdatasync:
      note_flush("syscall", (int)a[0]);
      return;
    case SYS_copy_file_range:
      note_fd("syscall", (int)a[0], 0);
      return;
    default:
      return;
  }
}

DEFINE(long, syscall, (long number, ...)) {
  long a[6];
  va_list rest;
  va_start(rest, number);
  for (int index = 0; index < 6; index += 1) a[index] = va_arg(rest, long);
  va_end(rest);
  TIMED;
  if (tripwire_watching()) RECORD(note_syscall(number, a));
  return REAL(syscall)(number, a[0], a[1], a[2], a[3], a[4], a[5]);
}
