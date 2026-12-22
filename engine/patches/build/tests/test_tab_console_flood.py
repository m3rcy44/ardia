from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parents[4]
CHROMIUM = REPO / 'engine/chromium/src'
TESTS = CHROMIUM / 'chrome/browser/ardia/tests'
INCLUDES = [TESTS / 'cli_agentic_track_b/stubs', TESTS / 'cli_fastpaths', CHROMIUM]
SOURCE = REPO / 'engine/ardiacore/src/ardia/core/ac_tab_diagnostics.cc'

FIXTURE = r"""
#include <cassert>
#include <deque>
#include <optional>
#include <string>
#include "base/time/time.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_console_allowance.h"

namespace blink::mojom { enum class ConsoleMessageLevel { kVerbose, kInfo, kWarning, kError }; }
using Level = blink::mojom::ConsoleMessageLevel;
namespace content { struct RenderFrameHost { bool allowed = true; }; }
namespace base { std::string UTF16ToUTF8(const std::u16string& text) { return {text.begin(), text.end()}; } }

int full_work = 0;
struct GURL { std::string text; explicit GURL(std::string value) : text(std::move(value)) {} };
std::string DiagnosticsUrl(const GURL& url) { ++full_work; return url.text; }
const char* LevelName(Level level) { return level == Level::kError ? "error" : level == Level::kWarning ? "warning" : "info"; }
const char* FrameName(content::RenderFrameHost*) { return "main"; }
bool Recordable(content::RenderFrameHost* frame) { return frame->allowed; }
double SeqValue(uint64_t seq) { return static_cast<double>(seq); }
constexpr size_t kMessageUnits = 1000, kImportantConsoleCap = 150, kOtherConsoleCap = 50;
constexpr size_t kFailedNetworkCap = 100, kOtherNetworkCap = 150;
std::string Clipped(const std::u16string& text, size_t units, bool* clipped) {
  *clipped = text.size() > units;
  return base::UTF16ToUTF8(text.substr(0, units));
}

@RINGS@

struct Observer {
  virtual void OnDidAddMessageToConsole(content::RenderFrameHost*, Level, const std::u16string&, int32_t,
                                        const std::u16string&, const std::optional<std::u16string>&) = 0;
};
struct TabDiagnostics : Observer {
@READ@
@MESSAGE@
@RECORD@
@STATE@
};

std::string Text(const base::ListValue& list, size_t at) { return *list[at].GetDict().FindString("message"); }

int main() {
  content::RenderFrameHost frame, refused{false};
  TabDiagnostics tab;
  const auto say = [&](Level level, const std::u16string& text, content::RenderFrameHost* from) {
    tab.OnDidAddMessageToConsole(from, level, text, 1, u"https://a.test/x.js", std::nullopt);
  };
  const auto console = [&](uint64_t since) { return std::move(*tab.Read(since).FindList("console")); };

  for (int i = 0; i < 832; ++i) say(Level::kWarning, u"noisy page", &frame);
  assert(full_work == 832 && console(0).size() == 150 && Text(console(0), 149) == "noisy page");

  base::TimeTicks::Advance(base::Seconds(1));
  full_work = 0;
  for (int i = 0; i < 50000; ++i) say(Level::kInfo, u"flood", &frame);
  assert(full_work == 10000);
  say(Level::kError, u"the one that matters", &frame);
  base::ListValue seen = console(0);
  assert(Text(seen, seen.size() - 1) == "the one that matters");
  assert(Text(seen, seen.size() - 2) == ardia::LeftOutConsoleText(40000));
  assert(console(0).size() == seen.size());

  base::TimeTicks::Advance(base::Seconds(1));
  say(Level::kInfo, u"back to normal", &frame);
  seen = console(0);
  assert(Text(seen, seen.size() - 1) == "back to normal");

  for (int i = 0; i < 11000; ++i) say(Level::kInfo, u"a flood with nothing after it", &frame);
  seen = console(0);
  assert(Text(seen, seen.size() - 1) == ardia::LeftOutConsoleText(1001));

  base::TimeTicks::Advance(base::Seconds(1));
  full_work = 0;
  say(Level::kInfo, u"secret", &refused);
  assert(full_work == 0 && console(0).size() == seen.size());
}
"""


def between(source, start, end):
    offset = source.index(start)
    return source[offset:source.index(end, offset + len(start))]


class TabConsoleFloodTests(unittest.TestCase):
    def test_a_flood_costs_little_and_is_counted(self):
        compiler = shutil.which('clang++') or shutil.which('c++')
        self.assertIsNotNone(compiler, 'needs a C++ compiler')
        source = SOURCE.read_text()
        parts = {
            'RINGS': between(source, 'struct Entry {', 'class TabDiagnostics : public'),
            'READ': between(source, '  base::DictValue Read(', '  void ClearBefore('),
            'MESSAGE': between(source, '  void OnDidAddMessageToConsole(', '  void ResourceLoadComplete('),
            'RECORD': between(source, '  void NoteLeftOut() {', '  uint64_t next_seq_'),
            'STATE': between(source, '  uint64_t next_seq_', '  WEB_CONTENTS_USER_DATA_KEY_DECL'),
        }
        program = FIXTURE
        for name, text in parts.items():
            program = program.replace(f'@{name}@', text)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'flood.cc'
            path.write_text(program)
            binary = Path(directory) / 'flood'
            subprocess.run([compiler, '-std=c++20', '-UNDEBUG', *(f'-I{folder}' for folder in INCLUDES),
                            path, '-o', binary], check=True)
            subprocess.run([binary], check=True)


if __name__ == '__main__':
    unittest.main()
