// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CONSOLE_ALLOWANCE_H_
#define CHROME_BROWSER_ARDIA_AC_CONSOLE_ALLOWANCE_H_

#include <cstdint>
#include <string>
#include <utility>

#include "base/time/time.h"

namespace ardia {

class ConsoleAllowance {
 public:
  static constexpr uint32_t kEachSecond = 10000;

  bool Take(base::TimeTicks now) {
    if (started_.is_null() || now - started_ >= base::Seconds(1)) {
      started_ = now;
      taken_ = 0;
    }
    if (taken_ < kEachSecond) {
      ++taken_;
      return true;
    }
    ++left_out_;
    return false;
  }

  uint64_t TakeLeftOut() { return std::exchange(left_out_, 0); }

 private:
  base::TimeTicks started_;
  uint32_t taken_ = 0;
  uint64_t left_out_ = 0;
};

inline std::string LeftOutConsoleText(uint64_t left_out) {
  return "Ardia left out " + std::to_string(left_out) +
         " console messages because this page sent too many at once.";
}

}

#endif
