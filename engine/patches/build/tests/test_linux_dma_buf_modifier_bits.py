from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

REPO = Path(__file__).resolve().parents[4]
NAME = 'chromium-linux-dma-buf-modifier-bits.patch'
PATCH = REPO / 'engine/patches' / NAME

FIXTURE = r"""
#include <bit>
#include <cassert>
#include <cstdint>
#include <cstdlib>
#include <limits>
#include <vector>

using EGLint = int32_t;
namespace base {
template <class To, class From> To bit_cast(From value) { return std::bit_cast<To>(value); }
}
template <class T> void PushEGLintOrDie(T value, std::vector<EGLint>& attrs) {
  if (value > static_cast<T>(std::numeric_limits<EGLint>::max())) std::abort();
  attrs.push_back(static_cast<EGLint>(value));
}

int main() {
  constexpr EGLint kPlaneLoModifierAttrs[] = {1}, kPlaneHiModifierAttrs[] = {2};
  constexpr int attrs_plane = 0;
  for (const uint64_t modifier : {0x02000001D0CA0400ull, 0x0100000000000001ull, 0xFFFFFFFF80000000ull}) {
    std::vector<EGLint> attrs;
@LINES@
    assert(attrs.size() == 4 && attrs[0] == 1 && attrs[2] == 2);
    assert(static_cast<uint32_t>(attrs[1]) == static_cast<uint32_t>(modifier));
    assert(static_cast<uint32_t>(attrs[3]) == static_cast<uint32_t>(modifier >> 32));
  }
}
"""


class LinuxDmaBufModifierBitsTests(unittest.TestCase):
    def test_only_linux_gets_the_patch(self):
        self.assertIn(f'chromium {NAME} linux', (REPO / 'engine/patches/series').read_text().splitlines())

    def test_a_modifier_with_its_highest_bit_set_reaches_egl_unchanged(self):
        compiler = shutil.which('c++') or shutil.which('clang++')
        self.assertIsNotNone(compiler, 'needs a C++ compiler')
        after = '\n'.join(line[1:] for line in PATCH.read_text().splitlines()
                          if line.startswith((' ', '+')) and not line.startswith('+++'))
        start = after.index('        attrs.push_back(kPlaneLoModifierAttrs')
        lines = after[start:after.index('\n      }\n', start)]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'modifier.cc'
            path.write_text(FIXTURE.replace('@LINES@', lines))
            binary = Path(directory) / 'modifier'
            subprocess.run([compiler, '-std=c++20', '-UNDEBUG', path, '-o', binary], check=True)
            subprocess.run([binary], check=True)


if __name__ == '__main__':
    unittest.main()
