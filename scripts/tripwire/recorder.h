#ifndef ARDIA_TRIPWIRE_RECORDER_H
#define ARDIA_TRIPWIRE_RECORDER_H

#include <stddef.h>
#include <stdint.h>

#define TRIPWIRE_MAGIC 0x3330455249575254ull
#define TRIPWIRE_MAX_FRAMES 160
#define TRIPWIRE_MAX_MODULES 768
#define TRIPWIRE_MAX_ENTRIES 32768
#define TRIPWIRE_MAX_JOURNAL 262144
#define TRIPWIRE_TARGET_BYTES 120
#define TRIPWIRE_CALL_BYTES 32
#define TRIPWIRE_PATH_BYTES 232
#define TRIPWIRE_ID_BYTES 20

enum tripwire_kind {
  TRIPWIRE_FILE = 1,
  TRIPWIRE_FLUSH,
  TRIPWIRE_SOCKET,
  TRIPWIRE_PIPE,
  TRIPWIRE_PROCESS,
  TRIPWIRE_CONDITION,
  TRIPWIRE_SEMAPHORE,
  TRIPWIRE_JOIN,
  TRIPWIRE_LOCK,
  TRIPWIRE_SLEEP,
  TRIPWIRE_POLL,
  TRIPWIRE_DNS,
  TRIPWIRE_MESSAGE,
  TRIPWIRE_LIBRARY,
};

struct tripwire_module {
  uint64_t start;
  uint64_t end;
  uint64_t bias;
  uint32_t id_length;
  uint8_t id[TRIPWIRE_ID_BYTES];
  char path[TRIPWIRE_PATH_BYTES];
};

struct tripwire_entry {
  uint64_t hash;
  uint64_t count;
  uint32_t kind;
  uint32_t frame_count;
  uint32_t unwound;
  uint32_t reserved;
  uint64_t nanos;
  uint64_t longest;
  uint64_t first;
  char call[TRIPWIRE_CALL_BYTES];
  char target[TRIPWIRE_TARGET_BYTES];
  uint64_t frames[TRIPWIRE_MAX_FRAMES];
};

struct tripwire_step {
  uint32_t entry;
  uint32_t thread;
};

struct tripwire_table {
  uint64_t magic;
  uint32_t header_bytes;
  uint32_t module_bytes;
  uint32_t entry_bytes;
  uint32_t max_modules;
  uint32_t max_entries;
  uint32_t max_frames;
  uint32_t max_journal;
  uint32_t reserved;
  uint32_t module_count;
  uint32_t entry_count;
  uint64_t dropped;
  uint64_t noted;
  uint64_t pid;
  uint64_t all_threads;
  char program[TRIPWIRE_PATH_BYTES];
  struct tripwire_module modules[TRIPWIRE_MAX_MODULES];
  struct tripwire_entry entries[TRIPWIRE_MAX_ENTRIES];
  struct tripwire_step journal[TRIPWIRE_MAX_JOURNAL];
};

struct tripwire_span {
  uint64_t started;
  uint32_t entry;
};

struct tripwire_platform {
  uint64_t (*now)(void);
  uint64_t (*thread)(void);
  uint64_t (*process)(void);
  int (*module)(uintptr_t address, struct tripwire_module *into);
  uint32_t (*backtrace)(uintptr_t *into, uint32_t room, uint32_t *unwound);
  struct tripwire_table *(*map)(const char *path, size_t bytes);
  void (*unloaded)(void);
};

void tripwire_start(const struct tripwire_platform *platform, const char *folder, const char *program, int all_threads);
int tripwire_watching(void);
void tripwire_unloaded(void);
void tripwire_begin(void);
void tripwire_started(struct tripwire_span *span);
void tripwire_finish(struct tripwire_span *span);
void tripwire_note(enum tripwire_kind kind, const char *call, const char *target);

#endif
