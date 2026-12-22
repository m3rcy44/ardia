#include <sys/stat.h>

#define TEXT(name) #name
#define PATH(name) "/no/such/" TEXT(name)

__attribute__((noinline)) int SITE(void) {
  struct stat info;
  return stat(PATH(SITE), &info) + 1;
}
