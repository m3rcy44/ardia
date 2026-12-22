from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parents[4]
WINDOWS = REPO / 'scripts/windows/engine'
NAME = 'chromium-win-cancelled-sign-out.patch'
COMPILER = shutil.which('clang++') or shutil.which('g++')
START = 'bool BrowserDesktopWindowTreeHostWin::PreHandleMSG('
END = '    case WM_INITMENUPOPUP:'

STUBS = r'''
#include <cassert>
#include <cstdint>
#include <cstring>
#include <initializer_list>
using UINT = unsigned;
using WPARAM = std::uintptr_t;
using LPARAM = std::intptr_t;
using LRESULT = std::intptr_t;
constexpr UINT WM_QUERYENDSESSION = 0x11, WM_ENDSESSION = 0x16;
constexpr LPARAM ENDSESSION_LOGOFF = static_cast<LPARAM>(0x80000000);
int ended = 0, passed_on = 0;
namespace chrome {
void SessionEnding() { ++ended; }
}
struct DesktopWindowTreeHostWin {
  bool PreHandleMSG(UINT, WPARAM, LPARAM, LRESULT*) {
    ++passed_on;
    return false;
  }
};
struct BrowserDesktopWindowTreeHostWin : DesktopWindowTreeHostWin {
  bool PreHandleMSG(UINT message, WPARAM w_param, LPARAM l_param, LRESULT* result);
};
'''

REST = r'''
  }
  return DesktopWindowTreeHostWin::PreHandleMSG(message, w_param, l_param, result);
}
int main(int, char** argv) {
  const bool patched = !std::strcmp(argv[1], "patched");
  BrowserDesktopWindowTreeHostWin window;
  LRESULT result = 0;
  assert(!window.PreHandleMSG(WM_QUERYENDSESSION, 0, ENDSESSION_LOGOFF, &result));
  assert(ended == 0 && passed_on == 1);
  for (LPARAM why : {LPARAM{0}, ENDSESSION_LOGOFF}) {
    ended = passed_on = 0;
    assert(window.PreHandleMSG(WM_ENDSESSION, 0, why, &result) == !patched);
    assert(ended == !patched && passed_on == patched);
    ended = passed_on = 0;
    assert(window.PreHandleMSG(WM_ENDSESSION, 1, why, &result));
    assert(ended == 1 && passed_on == 0);
  }
}
'''


def function(sign):
    lines = [line[1:] for line in (WINDOWS / 'patches' / NAME).read_text().splitlines()
             if line.startswith((' ', sign)) and not line.startswith(('+++', '---'))]
    text = '\n'.join(lines)
    return text[text.index(START):text.index(END)]


class CancelledSignOutTests(unittest.TestCase):
    def test_the_windows_build_applies_it(self):
        self.assertIn(f'chromium {NAME}', (WINDOWS / 'series-win').read_text().splitlines())
        self.assertIn(NAME, (WINDOWS / 'accepted-patches.txt').read_text().splitlines())

    @unittest.skipUnless(COMPILER, 'needs a C++ compiler')
    def test_only_a_session_that_really_ends_closes_the_browser(self):
        with tempfile.TemporaryDirectory(prefix='ardia-cancelled-sign-out-') as root:
            for name, sign in (('upstream', '-'), ('patched', '+')):
                with self.subTest(name):
                    source, binary = Path(root, f'{name}.cc'), Path(root, name)
                    source.write_text(STUBS + function(sign) + REST)
                    subprocess.run([COMPILER, '-std=c++20', '-Wall', '-Werror', str(source), '-o', str(binary)], check=True)
                    subprocess.run([str(binary), name], check=True, timeout=10)


if __name__ == '__main__':
    unittest.main()
