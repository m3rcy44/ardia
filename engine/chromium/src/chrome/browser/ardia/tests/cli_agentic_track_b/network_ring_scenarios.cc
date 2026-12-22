#include <cstdio>
#include <cstdlib>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#define CHECK(cond)                                                          \
  do {                                                                       \
    if (!(cond)) {                                                           \
      std::fprintf(stderr, "CHECK failed at %s:%d: %s\n", __FILE__, __LINE__, \
                   #cond);                                                   \
      std::abort();                                                          \
    }                                                                        \
  } while (0)

#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_cli_console_ring.h"
#include "chrome/browser/ardia/ac_cli_hit_probe.h"
#include "chrome/browser/ardia/ac_cli_network_ring.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_page_delta.h"
#include "chrome/browser/ardia/ac_cli_page_script_id.h"
#include "chrome/browser/ardia/ac_cli_page_signals.h"
#include "chrome/browser/ardia/ac_cli_tab_ops.h"
#include "chrome/browser/ardia/ac_console_allowance.h"
#include "chrome/browser/browser_process.h"
#include "chrome/browser/devtools/devtools_availability_checker.h"
#include "cli_policy_shim.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "net/base/net_errors.h"
#include "third_party/blink/public/mojom/loader/resource_load_info.mojom.h"

namespace ardia {

static int g_page_delta_calls = 0;
static ardia::TabOpArgs g_last_tab_op_args;
static bool g_hold_page_delta = false;
static std::vector<ardia::TabOpDone> g_held_page_deltas;

base::ScopedClosureRunner StartTabOpCallback(content::WebContents*,
                                             TabOpArgs args,
                                             TabOpDone done) {
  ++g_page_delta_calls;
  g_last_tab_op_args = args;
  if (g_hold_page_delta) {
    g_held_page_deltas.push_back(std::move(done));
    return base::ScopedClosureRunner();
  }
  std::move(done).Run(base::DictValue()
                          .Set("snapshotGen", 4.0)
                          .Set("frameId", "MAIN-1")
                          .Set("mainNavSeq", 2.0)
                          .Set("unchanged", true)
                          .Set("fullRequired", false));
  return base::ScopedClosureRunner();
}

base::ScopedClosureRunner StartHitProbe(content::WebContents*,
                                        double,
                                        double,
                                        std::optional<int>,
                                        PageSignalReply reply) {
  std::move(reply).Run(base::DictValue().Set("ok", true));
  return base::ScopedClosureRunner();
}

base::DictValue HitProbeTotals() { return base::DictValue(); }

std::optional<std::string> PageScriptId(content::WebContents*) {
  return std::string("script-1");
}

void RunSetLeanModeSignal(content::WebContents*,
                          const base::DictValue&,
                          base::OnceCallback<void(base::expected<base::DictValue, std::string>)> cb) {
  std::move(cb).Run(base::DictValue().Set("ok", true));
}

}

namespace {

blink::mojom::ResourceLoadInfo MakeLoad(std::string url,
                                        std::string method,
                                        int status,
                                        int net_error,
                                        int64_t duration_ms,
                                        network::mojom::RequestDestination dest =
                                            network::mojom::RequestDestination::kFetch) {
  blink::mojom::ResourceLoadInfo info;
  info.final_url = GURL(url);
  info.method = std::move(method);
  info.http_status_code = status;
  info.net_error = net_error;
  info.request_destination = dest;
  info.load_timing_info.request_start =
      base::TimeTicks::Now() - base::Milliseconds(duration_ms);
  return info;
}

void TestSanitizeNetworkUrlAndFilter() {
  CHECK(ardia::SanitizeNetworkUrl(
            GURL("https://alice:hunter2@api.example.com/v1/users?token=abc#top")) ==
        "https://api.example.com/v1/users");
  CHECK(ardia::SanitizeNetworkUrl(
            GURL("blob:https://user:pw@app.example/id-123?secret=1#h")) ==
        "blob:https://app.example");
  CHECK(ardia::SanitizeNetworkUrl(GURL("data:text/plain;base64,SGVsbG8=")) ==
        "data:");
  CHECK(ardia::SanitizeNetworkUrl(GURL()) == "");

  CHECK(!ardia::ShouldRecordNetworkLoad(net::OK, 200, 150));
  CHECK(!ardia::ShouldRecordNetworkLoad(net::OK, 304, 50));
  CHECK(ardia::ShouldRecordNetworkLoad(net::ERR_TIMED_OUT, 0, 10));
  CHECK(ardia::ShouldRecordNetworkLoad(net::OK, 404, 12));
  CHECK(ardia::ShouldRecordNetworkLoad(net::OK, 503, 12));
  CHECK(ardia::ShouldRecordNetworkLoad(net::OK, 200, ardia::kSlowNetworkRequestMs));
}

void TestNetworkRingCaptureWithholdingEvictionAndOtr() {
  StubInspectionAllowed() = true;
  content::RenderFrameHost main_rfh;
  main_rfh.token = "MAIN";
  main_rfh.primary_main = true;
  content::RenderFrameHost sub_rfh;
  sub_rfh.token = "SUB";
  sub_rfh.primary_main = false;
  sub_rfh.parent = &main_rfh;

  content::WebContents wc;
  wc.main_frame = &main_rfh;
  ardia::WatchNetworkOf(&wc);

  content::GlobalRequestID req{1, 1};
  auto emit_load = [&](content::RenderFrameHost* rfh, blink::mojom::ResourceLoadInfo info) {
    GURL orig = info.final_url;
    wc.NotifyResourceLoadComplete(rfh, req, orig, info);
  };
  emit_load(&main_rfh, MakeLoad("https://ok.example/fast?k=1", "GET", 200, net::OK, 40));
  auto empty = ardia::NetworkDelta(&wc, 0, std::nullopt, 50);
  CHECK(empty.has_value());
  CHECK(empty->FindList("entries")->empty());

  emit_load(&main_rfh, MakeLoad("https://u:p@api.example/fail?secret=1#f", "POST", 500, net::OK, 120));
  emit_load(&sub_rfh, MakeLoad("https://cdn.example/slow.js?v=2", "GET", 200, net::OK, 2500,
                               network::mojom::RequestDestination::kScript));
  emit_load(&main_rfh, MakeLoad("https://down.example/x?a=b", "GET", 0, net::ERR_CONNECTION_REFUSED, 50));

  StubInspectionAllowed() = false;
  emit_load(&sub_rfh, MakeLoad("https://private.example/secret?x=1", "GET", 500, net::OK, 20));
  StubInspectionAllowed() = true;

  auto delta = ardia::NetworkDelta(&wc, 0, std::nullopt, 50);
  CHECK(delta.has_value());
  const auto* entries = delta->FindList("entries");
  CHECK(entries && entries->size() == 3);
  CHECK(delta->FindInt("withheld").value_or(0) == 1);
  CHECK(delta->FindInt("failed").value_or(0) == 2);
  CHECK(delta->FindInt("slow").value_or(0) == 1);
  CHECK(*(*entries)[0].GetDict().FindString("url") == "https://api.example/fail");
  CHECK(*(*entries)[0].GetDict().FindString("method") == "POST");
  CHECK((*entries)[0].GetDict().FindInt("status").value_or(0) == 500);
  CHECK((*entries)[0].GetDict().FindBool("failed").value_or(false));
  CHECK((*entries)[0].GetDict().FindBool("mainFrame").value_or(false));
  CHECK(*(*entries)[1].GetDict().FindString("url") == "https://cdn.example/slow.js");
  CHECK(*(*entries)[1].GetDict().FindString("resourceType") == "script");
  CHECK((*entries)[1].GetDict().FindBool("slow").value_or(false));
  CHECK(!(*entries)[1].GetDict().FindBool("mainFrame").value_or(true));
  CHECK(*(*entries)[2].GetDict().FindString("netError") == "CONNECTION_REFUSED");

  auto cursor = ardia::CurrentNetworkCursor(&wc);
  CHECK(cursor.seq == 4);
  CHECK(cursor.generation > 0);

  auto wrong_gen = ardia::NetworkDelta(&wc, 4, cursor.generation + 99, 50);
  CHECK(wrong_gen.has_value());
  CHECK(wrong_gen->FindBool("reset").value_or(false));
  CHECK(wrong_gen->FindList("entries")->size() == 3);

  for (int i = 0; i < 230; ++i) {
    emit_load(&main_rfh, MakeLoad("https://flood.example/e" + std::to_string(i), "GET", 502, net::OK, 10));
  }
  auto overflow = ardia::NetworkDelta(&wc, 1, cursor.generation, 25);
  CHECK(overflow.has_value());
  CHECK(overflow->FindDouble("dropped").value_or(0) > 0);
  CHECK(overflow->FindBool("more").value_or(false));
  CHECK(overflow->FindList("entries")->size() == 25);

  content::WebContents otr_wc;
  otr_wc.default_ctx.off_the_record = true;
  otr_wc.main_frame = &main_rfh;
  ardia::WatchNetworkOf(&otr_wc);
  auto otr_res = ardia::NetworkDelta(&otr_wc, 0, std::nullopt, 10);
  CHECK(!otr_res.has_value());

  StubBrowserProcess().prefs.remote_debugging_allowed = false;
  auto dbg_off = ardia::NetworkDelta(&wc, 0, std::nullopt, 10);
  CHECK(!dbg_off.has_value());
  StubBrowserProcess().prefs.remote_debugging_allowed = true;

  content::WebContents priv_wc;
  priv_wc.main_frame = &main_rfh;
  priv_wc.committed_url = GURL("chrome://settings");
  auto priv_res = ardia::NetworkDelta(&priv_wc, 0, std::nullopt, 10);
  CHECK(!priv_res.has_value());

  content::WebContents file_wc;
  file_wc.main_frame = &main_rfh;
  file_wc.committed_url = GURL("file:///tmp/notes.html");
  auto file_plugin = ardia::NetworkDelta(&file_wc, 0, std::nullopt, 10, false);
  CHECK(!file_plugin.has_value());

  content::RenderFrameHost child_rfh;
  child_rfh.token = "CHILD-TIGHT";
  child_rfh.primary_main = false;
  child_rfh.parent = &main_rfh;
  child_rfh.url = GURL("https://blocked-later.example/frame");
  content::WebContents tight_wc;
  tight_wc.main_frame = &main_rfh;
  tight_wc.committed_url = GURL("https://ok.example/");
  ardia::WatchNetworkOf(&tight_wc);
  auto load_later = MakeLoad("https://blocked-later.example/api", "GET", 500, net::OK, 20);
  tight_wc.NotifyResourceLoadComplete(&child_rfh, req, load_later.final_url, load_later);
  auto before_tighten = ardia::NetworkDelta(&tight_wc, 0, std::nullopt, 10, false);
  CHECK(before_tighten.has_value());
  CHECK(before_tighten->FindList("entries")->size() == 1);
  CHECK(before_tighten->FindBool("allowFilePages") == false);
  StubUrlInspectionFilter() = [](const GURL& u) {
    return u.spec().find("blocked-later.example") == std::string::npos;
  };
  auto after_tighten = ardia::NetworkDelta(&tight_wc, 0, std::nullopt, 10);
  CHECK(after_tighten.has_value());
  CHECK(after_tighten->FindList("entries")->empty());
  CHECK(after_tighten->FindInt("withheld").value_or(0) == 1);
  StubUrlInspectionFilter() = nullptr;

  content::RenderFrameHost hist_rfh;
  hist_rfh.token = "HIST-1";
  hist_rfh.url = GURL("file:///Users/alice/secret.html");
  content::WebContents hist_wc;
  hist_wc.main_frame = &hist_rfh;
  hist_wc.committed_url = GURL("file:///Users/alice/secret.html");
  ardia::WatchNetworkOf(&hist_wc);
  ardia::WatchConsoleOf(&hist_wc);
  auto file_sub = MakeLoad("file:///Users/alice/taxes.css", "GET", 0,
                           net::ERR_FAILED, 10);
  hist_wc.NotifyResourceLoadComplete(&hist_rfh, req, file_sub.final_url,
                                     file_sub);
  auto file_https = MakeLoad("https://cdn.example/fail", "GET", 500, net::OK, 20);
  hist_wc.NotifyResourceLoadComplete(&hist_rfh, req, file_https.final_url,
                                     file_https);
  hist_wc.NotifyConsoleMessage(&hist_rfh, blink::mojom::ConsoleMessageLevel::kError,
                               u"Secret file error", 1,
                               u"file:///Users/alice/secret.js");

  hist_rfh.url = GURL("https://public.example/page");
  hist_wc.committed_url = GURL("https://public.example/page");
  auto pub_load = MakeLoad("https://public.example/api", "GET", 502, net::OK, 30);
  hist_wc.NotifyResourceLoadComplete(&hist_rfh, req, pub_load.final_url,
                                     pub_load);
  hist_wc.NotifyConsoleMessage(&hist_rfh, blink::mojom::ConsoleMessageLevel::kError,
                               u"Public error", 5,
                               u"https://public.example/app.js");

  auto plug_net = ardia::NetworkDelta(&hist_wc, 0, std::nullopt, 20, false);
  CHECK(plug_net.has_value());
  CHECK(plug_net->FindBool("allowFilePages") == false);
  CHECK(plug_net->FindInt("withheld").value_or(0) == 2);
  const auto* plug_net_entries = plug_net->FindList("entries");
  CHECK(plug_net_entries && plug_net_entries->size() == 1);
  CHECK(*(*plug_net_entries)[0].GetDict().FindString("url") ==
        "https://public.example/api");

  auto plug_con = ardia::ConsoleDelta(&hist_wc, 0, std::nullopt, 20, false);
  CHECK(plug_con.has_value());
  CHECK(plug_con->FindBool("allowFilePages") == false);
  CHECK(plug_con->FindInt("withheld").value_or(0) == 1);
  const auto* plug_con_entries = plug_con->FindList("entries");
  CHECK(plug_con_entries && plug_con_entries->size() == 1);
  CHECK(*(*plug_con_entries)[0].GetDict().FindString("text") == "Public error");

  bool sig_net_ok = false;
  auto c_sig_net = ardia::RunPageSignal(
      "Ardia.networkDelta", base::DictValue().Set("after", 0).Set("limit", 20),
      &hist_wc,
      base::BindOnce([](bool* ok, base::expected<base::DictValue, std::string> res) {
        CHECK(res.has_value());
        const auto* list = res->FindList("entries");
        CHECK(list && list->size() == 1);
        CHECK(*(*list)[0].GetDict().FindString("url") ==
              "https://public.example/api");
        CHECK(res->FindInt("withheld").value_or(0) == 2);
        *ok = true;
      }, &sig_net_ok),
      false);
  base::SequencedTaskRunner::GetCurrentDefault()->Drain();
  CHECK(sig_net_ok);

  auto cli_net = ardia::NetworkDelta(&hist_wc, 0, std::nullopt, 20, true);
  CHECK(cli_net.has_value());
  CHECK(cli_net->FindList("entries")->size() == 3);

  content::RenderFrameHost huge_rfh;
  huge_rfh.token = "HUGE-URL";
  huge_rfh.url = GURL("https://blocked-later.example/frame/" +
                      std::string(200000, 'c') + "?secret=" +
                      std::string(20000, 's'));
  content::WebContents huge_wc;
  huge_wc.main_frame = &huge_rfh;
  huge_wc.committed_url =
      GURL("https://public.example/page/" + std::string(200000, 'p'));
  ardia::WatchNetworkOf(&huge_wc);
  ardia::WatchConsoleOf(&huge_wc);
  auto huge_load = MakeLoad("https://huge.example/p/" +
                                std::string(200000, 'a') + "?q=" +
                                std::string(50000, 'b'),
                            "GET", 500, net::OK, 20);
  huge_wc.NotifyResourceLoadComplete(&huge_rfh, req, huge_load.final_url,
                                     huge_load);
  huge_wc.NotifyConsoleMessage(&huge_rfh, blink::mojom::ConsoleMessageLevel::kError,
                               u"Huge url warning", 1,
                               u"https://huge.example/app.js");
  auto huge_net = ardia::NetworkDelta(&huge_wc, 0, std::nullopt, 10);
  CHECK(huge_net.has_value());
  const auto* huge_list = huge_net->FindList("entries");
  CHECK(huge_list && huge_list->size() == 1);
  const std::string* huge_out_url = (*huge_list)[0].GetDict().FindString("url");
  CHECK(huge_out_url && huge_out_url->size() <= 512 &&
        huge_out_url->find('?') == std::string::npos);
  size_t seen_policy_url_max = 0;
  int policy_checks = 0;
  StubUrlInspectionFilter() = [&](const GURL& u) {
    ++policy_checks;
    seen_policy_url_max = std::max(seen_policy_url_max, u.spec().size());
    return u.spec().find("blocked-later.example") == std::string::npos;
  };
  huge_rfh.url = GURL("https://public.example/clean");
  auto huge_net_blocked = ardia::NetworkDelta(&huge_wc, 0, std::nullopt, 10);
  CHECK(huge_net_blocked.has_value());
  CHECK(huge_net_blocked->FindList("entries")->empty());
  CHECK(huge_net_blocked->FindInt("withheld").value_or(0) == 1);
  auto huge_con_blocked = ardia::ConsoleDelta(&huge_wc, 0, std::nullopt, 10);
  CHECK(huge_con_blocked.has_value());
  CHECK(huge_con_blocked->FindList("entries")->empty());
  CHECK(huge_con_blocked->FindInt("withheld").value_or(0) == 1);
  CHECK(policy_checks >= 2);
  CHECK(seen_policy_url_max <= 512);
  StubUrlInspectionFilter() = nullptr;

  content::RenderFrameHost blank_main;
  blank_main.token = "BLANK-MAIN";
  blank_main.url = GURL("https://public.example/host");
  content::WebContents blank_wc;
  blank_wc.main_frame = &blank_main;
  blank_wc.committed_url = GURL("https://public.example/host");
  ardia::WatchNetworkOf(&blank_wc);
  ardia::WatchConsoleOf(&blank_wc);
  {
    content::RenderFrameHost blank_child;
    blank_child.token = "BLANK-CHILD";
    blank_child.primary_main = false;
    blank_child.parent = &blank_main;
    blank_child.url = GURL("about:blank");
    blank_child.origin = url::Origin::Create(GURL("file:///Users/alice/secret.html"));
    auto sub_load = MakeLoad("https://cdn.example/from-blank", "GET", 500, net::OK, 15);
    blank_wc.NotifyResourceLoadComplete(&blank_child, req, sub_load.final_url, sub_load);
    blank_wc.NotifyConsoleMessage(&blank_child, blink::mojom::ConsoleMessageLevel::kError,
                                  u"Inherited file origin error", 2,
                                  u"https://cdn.example/app.js");

    content::RenderFrameHost ext_child;
    ext_child.token = "EXT-CHILD";
    ext_child.primary_main = false;
    ext_child.parent = &blank_main;
    ext_child.url = GURL("about:blank");
    ext_child.origin = url::Origin::Create(GURL("chrome-extension://abcdef/bg.html"));
    auto ext_load = MakeLoad("https://cdn.example/from-ext", "GET", 503, net::OK, 15);
    blank_wc.NotifyResourceLoadComplete(&ext_child, req, ext_load.final_url, ext_load);
    blank_wc.NotifyConsoleMessage(&ext_child, blink::mojom::ConsoleMessageLevel::kError,
                                  u"Inherited ext origin error", 3,
                                  u"https://cdn.example/ext.js");
  }
  auto blank_net = ardia::NetworkDelta(&blank_wc, 0, std::nullopt, 20, false);
  CHECK(blank_net.has_value());
  CHECK(blank_net->FindList("entries")->empty());
  CHECK(blank_net->FindInt("withheld").value_or(0) == 2);
  auto blank_con = ardia::ConsoleDelta(&blank_wc, 0, std::nullopt, 20, false);
  CHECK(blank_con.has_value());
  CHECK(blank_con->FindList("entries")->empty());
  CHECK(blank_con->FindInt("withheld").value_or(0) == 2);
}

void TestPageSignalsDispatch() {
  CHECK(ardia::IsPageSignalMethod("Ardia.networkDelta"));
  CHECK(ardia::IsPageSignalMethod("Ardia.pageDelta"));
  CHECK(!ardia::IsPageSignalMethod("Ardia.unknownMethod"));

  content::RenderFrameHost main_rfh;
  main_rfh.token = "MAIN-1";
  content::WebContents wc;
  wc.main_frame = &main_rfh;
  ardia::WatchNetworkOf(&wc);
  content::GlobalRequestID req{1, 1};
  auto load = MakeLoad("https://sig.example/api?secret=1", "GET", 500, net::OK, 30);
  wc.NotifyResourceLoadComplete(&main_rfh, req, load.final_url, load);

  bool got_net = false;
  auto c1 = ardia::RunPageSignal(
      "Ardia.networkDelta", base::DictValue().Set("after", 0).Set("limit", 10),
      &wc,
      base::BindOnce([](bool* flag, base::expected<base::DictValue, std::string> res) {
        CHECK(res.has_value());
        CHECK(res->FindList("entries")->size() == 1);
        *flag = true;
      }, &got_net));
  base::SequencedTaskRunner::GetCurrentDefault()->Drain();
  CHECK(got_net);

  bool got_bad = false;
  auto c2 = ardia::RunPageSignal(
      "Ardia.networkDelta", base::DictValue().Set("bogus", 1), &wc,
      base::BindOnce([](bool* flag, base::expected<base::DictValue, std::string> res) {
        CHECK(!res.has_value());
        *flag = true;
      }, &got_bad));
  base::SequencedTaskRunner::GetCurrentDefault()->Drain();
  CHECK(got_bad);

  bool got_page_delta = false;
  auto c3 = ardia::RunPageSignal(
      "Ardia.pageDelta",
      base::DictValue().Set("sinceGen", 3).Set("maxDeltaBytes", 16384), &wc,
      base::BindOnce([](bool* flag, base::expected<base::DictValue, std::string> res) {
        CHECK(res.has_value());
        CHECK(res->FindBool("unchanged").value_or(false));
        *flag = true;
      }, &got_page_delta));
  base::SequencedTaskRunner::GetCurrentDefault()->Drain();
  CHECK(got_page_delta);
  CHECK(ardia::g_page_delta_calls == 1);
  CHECK(ardia::g_last_tab_op_args.kind == ardia::TabOpKind::kPageDelta);
  CHECK(ardia::g_last_tab_op_args.since_gen == 3);
  CHECK(ardia::g_last_tab_op_args.max_delta_bytes == 16384);

  auto totals = ardia::PageSignalTotals();
  CHECK(totals.FindDouble("networkReads").value_or(0) >= 1.0);
  CHECK(totals.FindDouble("pageDeltaReads").value_or(0) >= 1.0);

  ardia::g_hold_page_delta = true;
  std::vector<base::ScopedClosureRunner> held_cancels;
  for (int i = 0; i < 4; ++i) {
    held_cancels.push_back(ardia::RunPageSignal(
        "Ardia.pageDelta", base::DictValue().Set("sinceGen", 1), &wc,
        base::BindOnce([](base::expected<base::DictValue, std::string>) {})));
  }
  bool cap_rejected = false;
  auto c_over = ardia::RunPageSignal(
      "Ardia.pageDelta", base::DictValue().Set("sinceGen", 1), &wc,
      base::BindOnce([](bool* flag, base::expected<base::DictValue, std::string> res) {
        CHECK(!res.has_value());
        *flag = true;
      }, &cap_rejected));
  base::SequencedTaskRunner::GetCurrentDefault()->Drain();
  CHECK(cap_rejected);
  held_cancels.clear();
  ardia::g_held_page_deltas.clear();
  ardia::g_hold_page_delta = false;
  bool after_cancel_ok = false;
  auto c_after = ardia::RunPageSignal(
      "Ardia.pageDelta", base::DictValue().Set("sinceGen", 1), &wc,
      base::BindOnce([](bool* flag, base::expected<base::DictValue, std::string> res) {
        CHECK(res.has_value());
        *flag = true;
      }, &after_cancel_ok));
  CHECK(!after_cancel_ok);
  base::SequencedTaskRunner::GetCurrentDefault()->Drain();
  CHECK(after_cancel_ok);
}

}

void TestAConsoleFloodIsLeftOutAndCounted() {
  using Level = blink::mojom::ConsoleMessageLevel;
  content::RenderFrameHost rfh;
  rfh.token = "FLOOD-1";
  rfh.url = GURL("https://flood.test/");
  content::WebContents wc;
  wc.main_frame = &rfh;
  wc.committed_url = GURL("https://flood.test/");
  ardia::WatchConsoleOf(&wc);
  constexpr int kFlood = 50000;
  const int kept_before = ardia::ConsoleRingTotals().FindInt("captured").value_or(0);
  for (int i = 0; i < kFlood; ++i) {
    wc.NotifyConsoleMessage(&rfh, Level::kWarning, u"flood", 1, u"https://flood.test/a.js");
  }
  const int kept = ardia::ConsoleRingTotals().FindInt("captured").value_or(0) - kept_before;
  CHECK(kept == ardia::ConsoleAllowance::kEachSecond);

  auto during = ardia::ConsoleDelta(&wc, 0, std::nullopt, 200, false);
  CHECK(during.has_value());
  const base::ListValue* entries = during->FindList("entries");
  CHECK(entries->size() == 200);
  const base::DictValue& note = (*entries)[199].GetDict();
  CHECK(*note.FindString("text") ==
        ardia::LeftOutConsoleText(kFlood - ardia::ConsoleAllowance::kEachSecond));
  CHECK(*note.FindString("level") == "warning");
  CHECK(!*during->FindBool("more"));

  base::TimeTicks::Advance(base::Seconds(1));
  wc.NotifyConsoleMessage(&rfh, Level::kError, u"after the flood", 1, u"https://flood.test/a.js");
  auto after = ardia::ConsoleDelta(&wc, static_cast<uint64_t>(*during->FindDouble("next")),
                                   std::nullopt, 200, false);
  CHECK(after->FindList("entries")->size() == 1);
  CHECK(*(*after->FindList("entries"))[0].GetDict().FindString("text") == "after the flood");
}

int main() {
  TestSanitizeNetworkUrlAndFilter();
  TestAConsoleFloodIsLeftOutAndCounted();
  TestNetworkRingCaptureWithholdingEvictionAndOtr();
  TestPageSignalsDispatch();
  std::puts("track b network ring scenarios passed");
  return 0;
}
