#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#include <linux/futex.h>
#include <semaphore.h>
#include <sys/syscall.h>

#define NAMED __attribute__((noinline))

static pthread_mutex_t mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t condition = PTHREAD_COND_INITIALIZER;
static int ready;
static atomic_int worked;

static void *answer(void *unused) {
  (void)unused;
  pthread_mutex_lock(&mutex);
  ready = 1;
  pthread_cond_signal(&condition);
  pthread_mutex_unlock(&mutex);
  return NULL;
}

static void *read_elsewhere(void *path) {
  close(open(path, O_RDONLY));
  atomic_store(&worked, 1);
  return NULL;
}

NAMED void wait_for_a_file(const char *path) {
  int fd = open(path, O_RDWR | O_CREAT, 0600);
  if (write(fd, "x", 1) != 1) abort();
  struct stat info;
  if (fstat(fd, &info)) abort();
  fsync(fd);
  close(fd);
}

#ifdef __x86_64__
#define OLD_STAT_VERSION 1
#else
#define OLD_STAT_VERSION 0
#endif

NAMED void check_a_file_the_old_way(const char *path) {
  struct stat info;
#ifdef __linux__
  int (*old)(int, int, const char *, struct stat *, int) = (int (*)(int, int, const char *, struct stat *, int))dlsym(RTLD_DEFAULT, "__fxstatat");
  if (!old || old(OLD_STAT_VERSION, AT_FDCWD, path, &info, 0)) abort();
#else
  if (fstatat(AT_FDCWD, path, &info, 0)) abort();
#endif
}

NAMED void wait_for_a_condition(void) {
  pthread_t thread;
  pthread_mutex_lock(&mutex);
  pthread_create(&thread, NULL, answer, NULL);
  while (!ready) pthread_cond_wait(&condition, &mutex);
  pthread_mutex_unlock(&mutex);
  pthread_join(thread, NULL);
}

NAMED void wait_for_a_socket(void) {
  int pair[2];
  char byte;
  if (socketpair(AF_UNIX, SOCK_STREAM, 0, pair)) abort();
  if (send(pair[0], "x", 1, MSG_DONTWAIT) != 1) abort();
  if (recv(pair[1], &byte, 1, 0) != 1) abort();
  struct pollfd idle = {.fd = pair[1], .events = POLLIN};
  poll(&idle, 1, 0);
  poll(&idle, 1, 1);
  int pipes[24];
  struct pollfd many[13];
  for (int index = 0; index < 12; index += 1) {
    if (pipe(&pipes[index * 2])) abort();
    many[index] = (struct pollfd){.fd = pipes[index * 2], .events = POLLIN};
  }
  many[12] = idle;
  poll(many, 13, 1);
  struct pollfd with_closed[2] = {idle, {.fd = 9999, .events = POLLIN}};
  poll(with_closed, 2, 1);
  for (int index = 0; index < 24; index += 1) close(pipes[index]);
  close(pair[0]);
  close(pair[1]);
}

NAMED void wait_for_a_lock(void) {
  uint32_t value = 0;
  struct timespec limit = {.tv_nsec = 1000};
  syscall(SYS_futex, &value, FUTEX_WAIT | FUTEX_PRIVATE_FLAG, 0, &limit, NULL, 0);
}

NAMED void wait_for_a_semaphore(void) {
  sem_t semaphore;
  sem_init(&semaphore, 0, 1);
  sem_wait(&semaphore);
  sem_destroy(&semaphore);
}

NAMED void wait_for_a_program(void) {
  pid_t child = fork();
  if (child == 0) _exit(0);
  if (waitpid(child, NULL, 0) != child) abort();
}

NAMED int look_inside_a_callback(const void *left, const void *right) {
  struct stat info;
  if (stat("/no/such/callback", &info) == 0) abort();
  return *(const int *)left - *(const int *)right;
}

NAMED void wait_for_an_answer_that_never_comes(void) {
  int pair[2];
  char byte;
  if (socketpair(AF_UNIX, SOCK_STREAM, 0, pair)) abort();
  puts("stuck");
  fflush(stdout);
  if (recv(pair[1], &byte, 1, 0) != 1) abort();
}

static void call_library(const char *path, const char *site) {
  void *library = dlopen(path, RTLD_NOW | RTLD_LOCAL);
  int (*call)(void) = library ? (int (*)(void))dlsym(library, site) : NULL;
  if (!call || call()) abort();
  dlclose(library);
}

int main(int count, char **arguments) {
  if (count != 2 && count != 4) return 64;
  uint64_t (*mark)(void) = (uint64_t(*)(void))dlsym(RTLD_DEFAULT, "ardia_tripwire_mark");
  if (!mark) return 65;
  if (!strcmp(arguments[1], "--stuck")) wait_for_an_answer_that_never_comes();
  pthread_t worker;
  struct stat info;
  wait_for_a_file(arguments[1]);
  uint64_t before = mark();
  pthread_create(&worker, NULL, read_elsewhere, arguments[1]);
  while (!atomic_load(&worked)) sched_yield();
  uint64_t after_worker = mark();
  wait_for_a_condition();
  wait_for_a_socket();
  wait_for_a_lock();
  wait_for_a_program();
  usleep(20000);
  wait_for_a_semaphore();
  check_a_file_the_old_way(arguments[1]);
  if (stat("/no/such/file", &info) == 0) return 66;
  call_library(arguments[2], "first_site");
  call_library(arguments[3], "second_site");
  int pair[2] = {2, 1};
  qsort(pair, 2, sizeof pair[0], look_inside_a_callback);
  printf("%llu %llu %llu\n", (unsigned long long)before, (unsigned long long)after_worker, (unsigned long long)mark());
  fflush(stdout);
  _exit(0);
}
