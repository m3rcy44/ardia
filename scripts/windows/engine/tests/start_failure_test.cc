#include "ardia/win/start_failure.h"

#include <iostream>
#include <set>
#include <string>

namespace {

using namespace ardia_win::start_failure;

int failures = 0;

void Expect(bool held, const std::string& what) {
  if (!held) {
    std::cerr << "FAIL " << what << "\n";
    ++failures;
  }
}

std::wstring LibraryText(uint32_t error, const std::wstring& log) {
  return DialogText(LibraryReason(error), LibraryAdvice(error), log);
}

bool Has(const std::wstring& text, const std::wstring& part) {
  return text.find(part) != std::wstring::npos;
}

void TestOnlyPolicyCodesSayWindowsBlockedArdia() {
  const std::set<uint32_t> blocked = {786,  1260, 4551, 4556, 4557,
                                      4558, 4559, 4580, 4581, 4582};
  for (uint32_t error = 0; error <= 16000; ++error) {
    const std::string name = "error " + std::to_string(error);
    const std::wstring text = LibraryText(error, L"");
    const bool policy = blocked.count(error) == 1;
    Expect(BlockedByPolicy(error) == policy, name + " is sorted");
    Expect(Has(text, L"(Windows error " + std::to_wstring(error) + L")"),
           name + " is shown");
    Expect(Has(text, L"Windows blocked Ardia because of a security policy") ==
               policy,
           name + " says who blocked it");
    Expect(Has(text, L"Installing Ardia again won't help.") == policy,
           name + " says installing again won't help");
    Expect(Has(text, L"usually fixes this") == (!policy && error != 577),
           name + " suggests installing again");
    Expect(!Has(text, L"urn off") && !Has(text, L"isable"),
           name + " never suggests switching protection off");
  }
}

void TestEveryOtherCodeKeepsItsText() {
  Expect(LibraryText(5, L"C:\\Logs\\launch.log") ==
             L"Ardia couldn't start.\n\nArdia's app library could not be "
             L"loaded (Windows error 5).\n\nInstalling Ardia again from "
             L"ardia.dev usually fixes this. The details are in "
             L"C:\\Logs\\launch.log.",
         "a load error keeps its text");
  Expect(LibraryText(126, L"") ==
             L"Ardia couldn't start.\n\nA file Ardia needs is missing from its "
             L"folder (Windows error 126).\n\nInstalling Ardia again from "
             L"ardia.dev usually fixes this.",
         "a missing file keeps its text");
}

void TestAFileWindowsCannotVerifyCanBeDamagedOrBlocked() {
  Expect(LibraryText(577, L"") ==
             L"Ardia couldn't start.\n\nWindows couldn't verify Ardia's app "
             L"library. The file may be damaged, or a security policy on this "
             L"PC may be blocking it (Windows error 577).\n\nIf installing "
             L"Ardia again from ardia.dev doesn't help, see "
             L"https://ardia.dev/docs/windows-blocked for what you can do.",
         "577 names both causes");
}

void TestThePolicyTextIsWhole() {
  Expect(LibraryText(4551, L"C:\\Logs\\launch.log") ==
             L"Ardia couldn't start.\n\nWindows blocked Ardia because of a "
             L"security policy on this PC, such as Smart App Control or one "
             L"set by your organization (Windows error 4551).\n\nInstalling "
             L"Ardia again won't help. See "
             L"https://ardia.dev/docs/windows-blocked for what you can do. "
             L"The details are in C:\\Logs\\launch.log.",
         "the policy text reads as written");
}

}

int main() {
  TestOnlyPolicyCodesSayWindowsBlockedArdia();
  TestEveryOtherCodeKeepsItsText();
  TestAFileWindowsCannotVerifyCanBeDamagedOrBlocked();
  TestThePolicyTextIsWhole();
  if (failures) {
    return 1;
  }
  std::cout << "start_failure_test passed\n";
  return 0;
}
