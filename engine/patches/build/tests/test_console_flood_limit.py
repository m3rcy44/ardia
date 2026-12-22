from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parents[4]
NAME = 'chromium-console-flood-limit.patch'
PATCH = REPO / 'engine/patches' / NAME

FIXTURE = r"""
#include <cassert>
#include <cstdint>
#include <string>
#include <utility>
#include <vector>

namespace base {
struct TimeDelta { int64_t ms; bool operator>=(TimeDelta other) const { return ms >= other.ms; } };
constexpr TimeDelta Seconds(int64_t s) { return {s * 1000}; }
struct TimeTicks {
  int64_t ms = 0;
  static int64_t now_ms;
  static TimeTicks Now() { return {now_ms}; }
  bool is_null() const { return ms == 0; }
  TimeDelta operator-(TimeTicks other) const { return {ms - other.ms}; }
};
int64_t TimeTicks::now_ms = 1;
}
using wtf_size_t = uint32_t;
struct String : std::string {
  using std::string::string;
  String(const std::string& text) : std::string(text) {}
  uint32_t length() const { return static_cast<uint32_t>(size()); }
  String substr(size_t at, size_t count) const { return std::string::substr(at, count); }
  static String Number(uint64_t n) { return std::to_string(n); }
};
String StrCat(std::initializer_list<String> parts) {
  String out;
  for (const String& part : parts) out += part;
  return out;
}
namespace mojom { enum class ConsoleMessageLevel { kVerbose, kInfo, kWarning, kError }; }
using Level = mojom::ConsoleMessageLevel;

struct Sent { Level level; String text; String source; String stack; };
std::vector<Sent> sent;
struct Host {
  void DidAddMessageToConsole(Level level, const String& text, int32_t, const String& source, const String& stack) {
    sent.push_back({level, text, source, stack});
  }
};
struct Runner {
  template <class Task> void PostDelayedTask(int, Task task, base::TimeDelta) { tasks.push_back(task); }
  Runner* operator->() { return this; }
  std::vector<std::pair<void*, struct LocalFrame*>> tasks;
} runner;
struct Scheduler { Runner& DefaultTaskRunner() { return runner; } };
struct Page { Scheduler scheduler; Scheduler& GetAgentGroupScheduler() { return scheduler; } };
struct LocalFrame {
  Page* page;
  Host host;
  Page* GetPage() { return page; }
  bool IsAttached() const { return page; }
  Host& GetLocalFrameHostRemote() { return host; }
};
#define FROM_HERE 0
template <class T> T* WrapWeakPersistent(T* value) { return value; }
template <class M> std::pair<void*, LocalFrame*> BindOnce(M, void* self, LocalFrame* frame) { return {self, frame}; }

struct ChromeClientImpl {
@DECLARED@
@STATE@
};
@DEFINED@

void Second(ChromeClientImpl& client) {
  base::TimeTicks::now_ms += 1000;
  auto due = std::exchange(runner.tasks, {});
  for (auto [self, frame] : due) client.ReportLeftOutConsoleMessages(frame);
}

int main() {
  Page page;
  LocalFrame frame{&page}, child{&page}, gone{nullptr};
  ChromeClientImpl client;
  const auto say = [&](LocalFrame& from, Level level, const String& text) {
    client.SendConsoleMessage(&from, level, text, 1, "https://a.test/x.js", String());
  };

  for (int i = 0; i < 832; ++i) say(frame, Level::kWarning, "noisy page");
  assert(sent.size() == 832 && runner.tasks.empty());
  Second(client);
  sent.clear();

  for (int i = 0; i < 50000; ++i) say(i % 2 ? frame : child, Level::kInfo, "flood");
  assert(sent.size() == 5000 && runner.tasks.size() == 1);
  say(frame, Level::kError, "the one that matters");
  assert(sent.size() == 5001 && sent.back().text == "the one that matters");
  Second(client);
  assert(sent.size() == 5002 && sent.back().level == Level::kWarning);
  assert(sent.back().text.find("left out 45000 console messages") != std::string::npos);
  say(frame, Level::kInfo, "back to normal");
  assert(sent.back().text == "back to normal");
  Second(client);
  assert(sent.size() == 5003);
  sent.clear();

  client.SendConsoleMessage(&frame, Level::kInfo, std::string(5000000, 'x'), 1, std::string(5000000, 'u'), std::string(5000000, 's'));
  assert(sent.size() == 1);
  assert(sent[0].text.size() == 16384 && sent[0].source.size() == 16384 && sent[0].stack.size() == 16384);
  sent.clear();
  Second(client);
  for (int i = 0; i < 5000; ++i) say(frame, Level::kInfo, std::string(16384, 'x'));
  size_t characters = 0;
  for (const Sent& one : sent) characters += one.text.size() + one.source.size();
  assert(characters <= 4000000 && sent.size() > 200);
  Second(client);
  sent.clear();

  for (int i = 0; i < 6000; ++i) say(gone, Level::kInfo, "no page");
  assert(sent.size() == 5000 && runner.tasks.empty());
  for (int i = 0; i < 10; ++i) say(frame, Level::kInfo, "flood again");
  assert(runner.tasks.size() == 1);
}
"""


def between(source, start, end):
    offset = source.index(start)
    return source[offset:source.index(end, offset)]


class ConsoleFloodLimitTests(unittest.TestCase):
    def setUp(self):
        self.after = '\n'.join(
            line[1:] for line in PATCH.read_text().splitlines()
            if line.startswith((' ', '+')) and not line.startswith('+++'))

    def test_every_desktop_platform_gets_the_patch(self):
        self.assertIn(f'chromium {NAME}', (REPO / 'engine/patches/series').read_text().splitlines())

    def test_a_flood_is_limited_and_reported_and_normal_pages_are_not(self):
        compiler = shutil.which('c++') or shutil.which('clang++')
        self.assertIsNotNone(compiler, 'needs a C++ compiler')
        program = FIXTURE.replace(
            '@DECLARED@', between(self.after, '  struct ConsoleAllowance {', '  // Returns WebAutofillClient')).replace(
            '@STATE@', between(self.after, '  ConsoleAllowance console_problems_;', '\n\n')).replace(
            '@DEFINED@', between(self.after, 'void ChromeClientImpl::SendConsoleMessage(', 'void ChromeClientImpl::AddMessageToConsole('))
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'flood.cc'
            path.write_text(program)
            binary = Path(directory) / 'flood'
            subprocess.run([compiler, '-std=c++20', '-UNDEBUG', '-Wall', '-Werror', path, '-o', binary], check=True)
            subprocess.run([binary], check=True)

    def test_the_page_side_sends_only_through_the_limit(self):
        added = self.after[self.after.index('void ChromeClientImpl::AddMessageToConsole('):]
        self.assertIn('SendConsoleMessage(local_frame, level, message', added)
        self.assertNotIn('DidAddMessageToConsole(\n        level', added)


if __name__ == '__main__':
    unittest.main()
