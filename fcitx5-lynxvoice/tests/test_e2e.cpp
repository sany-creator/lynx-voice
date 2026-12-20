#include "ndjson.h"

#include <cassert>
#include <cerrno>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <string>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include <vector>

#include <fcitx-utils/capabilityflags.h>
#include <fcitx-utils/event.h>
#include <fcitx-utils/eventloopinterface.h>
#include <fcitx-utils/key.h>
#include <fcitx-utils/testing.h>
#include <fcitx/addonmanager.h>
#include <fcitx/event.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputcontextmanager.h>
#include <fcitx/inputpanel.h>
#include <fcitx/instance.h>
#include <testfrontend_public.h>

namespace fs = std::filesystem;

namespace {

struct RecordedState {
    std::vector<std::string> clientPreedits;
    std::vector<std::string> panelPreedits;
    std::vector<std::string> commits;
    std::vector<std::string> receivedCommands;
    bool preeditWasUnderlined = false;
    bool clientPreeditClearedAtEnd = false;
    bool panelPreeditClearedAtEnd = false;
};

int makeListenSocket(const std::string &path) {
    ::unlink(path.c_str());
    int fd = ::socket(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    assert(fd >= 0);
    struct sockaddr_un addr {};
    addr.sun_family = AF_UNIX;
    assert(path.size() < sizeof(addr.sun_path));
    std::memcpy(addr.sun_path, path.c_str(), path.size() + 1);
    assert(::bind(fd, reinterpret_cast<struct sockaddr *>(&addr),
                  sizeof(addr)) == 0);
    assert(::listen(fd, 4) == 0);
    return fd;
}

void sendLine(int clientFd, const std::string &line) {
    size_t off = 0;
    while (off < line.size()) {
        ssize_t n =
            ::send(clientFd, line.data() + off, line.size() - off, MSG_NOSIGNAL);
        if (n > 0) {
            off += static_cast<size_t>(n);
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else {
            assert(false && "sendLine failed");
        }
    }
}

void writeFile(const fs::path &p, const std::string &content) {
    fs::create_directories(p.parent_path());
    std::ofstream out(p);
    assert(out.is_open());
    out << content;
}

} // namespace

int main() {
    char tmpl[] = "/tmp/lynxvoice-e2e-XXXXXX";
    char *tmpCStr = ::mkdtemp(tmpl);
    assert(tmpCStr != nullptr);
    const fs::path tmpDir(tmpCStr);
    const fs::path sockPath = tmpDir / "lynx-voice.sock";
    const fs::path cfgHome = tmpDir / "config";
    const fs::path dataHome = tmpDir / "data";

    writeFile(cfgHome / "fcitx5" / "conf" / "lynxvoice.conf",
              "TriggerMode=Hold\n"
              "SocketPath=" +
                  sockPath.string() +
                  "\n"
                  "Engine=mock\n"
                  "ShowPreedit=True\n"
                  "\n"
                  "[TriggerKey]\n"
                  "0=F8\n");

    ::setenv("SKIP_FCITX_PATH", "1", 1);
    ::setenv("XDG_CONFIG_HOME", cfgHome.c_str(), 1);
    ::setenv("XDG_CONFIG_DIRS", cfgHome.c_str(), 1);
    ::setenv("XDG_DATA_HOME", dataHome.c_str(), 1);
    ::setenv("XDG_RUNTIME_DIR", tmpDir.c_str(), 1);
    ::setenv("FCITX_ADDON_DIRS",
             (std::string(LYNXVOICE_BUILD_DIR) + ":/usr/lib/fcitx5").c_str(),
             1);
    ::setenv("XDG_DATA_DIRS",
             (std::string(LYNXVOICE_ADDON_DATA_DIR) + ":/usr/share").c_str(),
             1);
    ::setenv("FCITX_DATA_DIRS",
             (std::string(LYNXVOICE_ADDON_DATA_DIR) +
              ":/usr/share/fcitx5/testing:/usr/share/fcitx5")
                 .c_str(),
             1);

    int listenFd = makeListenSocket(sockPath.string());
    int clientFd = -1;
    lynxvoice::LineBuffer serverBuf;
    RecordedState state;

    char arg0[] = "test_e2e";
    char arg1[] = "--disable=all";
    char arg2[] = "--enable=testfrontend,testim,lynxvoice";
    char arg3[] = "--verbose=default=4";
    char *argv[] = {arg0, arg1, arg2, arg3};

    fcitx::Instance instance(4, argv);
    instance.addonManager().registerDefaultLoader(nullptr);

    std::vector<std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>>>
        watchers;
    watchers.emplace_back(instance.watchEvent(
        fcitx::EventType::InputContextUpdatePreedit,
        fcitx::EventWatcherPhase::Default, [&](fcitx::Event &event) {
            auto *ic =
                static_cast<fcitx::InputContextEvent &>(event).inputContext();
            const auto &text = ic->inputPanel().clientPreedit();
            if (text.empty()) {
                state.clientPreeditClearedAtEnd = true;
            } else {
                state.clientPreeditClearedAtEnd = false;
                state.clientPreedits.push_back(text.toString());
                if (text.size() > 0 &&
                    text.formatAt(0).test(fcitx::TextFormatFlag::Underline)) {
                    state.preeditWasUnderlined = true;
                }
            }
        }));
    watchers.emplace_back(instance.watchEvent(
        fcitx::EventType::InputContextUpdateUI,
        fcitx::EventWatcherPhase::Default, [&](fcitx::Event &event) {
            auto *uiEv =
                static_cast<fcitx::InputContextUpdateUIEvent *>(&event);
            if (uiEv->component() != fcitx::UserInterfaceComponent::InputPanel) {
                return;
            }
            const auto &text = uiEv->inputContext()->inputPanel().preedit();
            if (text.empty()) {
                state.panelPreeditClearedAtEnd = true;
            } else {
                state.panelPreeditClearedAtEnd = false;
                state.panelPreedits.push_back(text.toString());
            }
        }));
    watchers.emplace_back(instance.watchEvent(
        fcitx::EventType::InputContextCommitString,
        fcitx::EventWatcherPhase::Default, [&](fcitx::Event &event) {
            auto *ev = static_cast<fcitx::CommitStringEvent *>(&event);
            state.commits.push_back(ev->text());
        }));

    std::unique_ptr<fcitx::EventSourceIO> acceptSource;
    std::unique_ptr<fcitx::EventSourceIO> clientSource;
    std::unique_ptr<fcitx::EventSourceTime> driverTimer;
    int step = 0;
    fcitx::ICUUID uuid1{};
    fcitx::ICUUID uuid2{};
    fcitx::AddonInstance *testfrontend = nullptr;

    auto scheduleNext = [&](uint64_t delayMs) {
        driverTimer = instance.eventLoop().addTimeEvent(
            CLOCK_MONOTONIC, fcitx::now(CLOCK_MONOTONIC) + delayMs * 1000, 0,
            [&](fcitx::EventSourceTime *, uint64_t) {
                return false;
            });
    };

    auto onServerCommand = [&](const std::string &line) {
        state.receivedCommands.push_back(line);
        if (line.find("\"cmd\":\"start\"") != std::string::npos && step == 1) {
            // Two-pass rewrite test + non-fatal fallback error + stale session filtering + duplicate partial dedup
            sendLine(clientFd,
                     R"({"ev":"state","state":"recording","session_id":"s1","ts_us":1})"
                     "\n");
            sendLine(clientFd,
                     R"({"ev":"error","session_id":"s1","code":"cloud_unavailable","message":"fallback","fallback":"mock","ts_us":2})"
                     "\n");
            // Stale session_id events must be ignored and must not reset s1.
            sendLine(clientFd,
                     R"({"ev":"partial","session_id":"s0","engine":"mock","pass":1,"text":"STALE-PARTIAL","ts_us":2})"
                     "\n");
            sendLine(clientFd,
                     R"({"ev":"final","session_id":"s0","engine":"mock","pass":1,"text":"STALE-FINAL","ts_us":2})"
                     "\n");
            sendLine(clientFd,
                     R"({"ev":"partial","session_id":"s1","engine":"mock","pass":1,"text":"这个是频繁的","ts_us":3})"
                     "\n");
            // Duplicate partial must be skipped (no flicker).
            sendLine(clientFd,
                     R"({"ev":"partial","session_id":"s1","engine":"mock","pass":1,"text":"这个是频繁的","ts_us":3})"
                     "\n");
            sendLine(clientFd,
                     R"({"ev":"partial","session_id":"s1","engine":"mock","pass":1,"text":"这个是频繁的啊，不认识记下来，frequently","ts_us":4})"
                     "\n");
        } else if (line.find("\"cmd\":\"stop\"") != std::string::npos &&
                   step == 3) {
            sendLine(clientFd,
                     R"({"ev":"state","state":"correcting","session_id":"s1","ts_us":5})"
                     "\n");
            sendLine(clientFd,
                     R"({"ev":"final","session_id":"s1","engine":"mock","pass":2,"text":"这个是频繁的啊，不认识记下来，frequently，频繁的。","metrics":{"cold_start_ms":1.0,"ttfp_ms":20.0,"end_to_final_ms":5.0,"audio_dur_ms":4690.0},"ts_us":6})"
                     "\n");
            sendLine(clientFd,
                     R"({"ev":"state","state":"done","session_id":"s1","ts_us":7})"
                     "\n");
            sendLine(clientFd,
                     R"({"ev":"state","state":"idle","ts_us":8})" "\n");
        } else if (line.find("\"cmd\":\"start\"") != std::string::npos &&
                   step == 5) {
            sendLine(clientFd,
                     R"({"ev":"partial","session_id":"s2","engine":"mock","pass":1,"text":"panel-preedit","ts_us":9})"
                     "\n");
        } else if (line.find("\"cmd\":\"stop\"") != std::string::npos &&
                   step == 6) {
            sendLine(clientFd,
                     R"({"ev":"final","session_id":"s2","engine":"mock","pass":1,"text":"panel-final","metrics":{"cold_start_ms":1.0,"ttfp_ms":10.0,"end_to_final_ms":2.0,"audio_dur_ms":100.0},"ts_us":10})"
                     "\n");
        } else if (line.find("\"cmd\":\"start\"") != std::string::npos &&
                   step == 7) {
            // Daemon-initiated state: "idle" mid-session must clear preedit and reset.
            sendLine(clientFd,
                     R"({"ev":"state","state":"recording","session_id":"s3","ts_us":11})"
                     "\n");
            sendLine(clientFd,
                     R"({"ev":"partial","session_id":"s3","engine":"mock","pass":1,"text":"idle-will-clear","ts_us":12})"
                     "\n");
        } else if (line.find("\"cmd\":\"start\"") != std::string::npos &&
                   step == 10) {
            // Toggle mode Enter stop & commit.
            sendLine(clientFd,
                     R"({"ev":"state","state":"recording","session_id":"s4","ts_us":15})"
                     "\n");
            sendLine(clientFd,
                     R"({"ev":"partial","session_id":"s4","engine":"mock","pass":1,"text":"toggle-partial","ts_us":16})"
                     "\n");
        } else if (line.find("\"cmd\":\"stop\"") != std::string::npos &&
                   step == 11) {
            sendLine(clientFd,
                     R"({"ev":"final","session_id":"s4","engine":"mock","pass":1,"text":"toggle-final","ts_us":17})"
                     "\n");
        }
    };

    acceptSource = instance.eventLoop().addIOEvent(
        listenFd, fcitx::IOEventFlag::In,
        [&](fcitx::EventSourceIO *, int, fcitx::IOEventFlags) {
            int c = ::accept4(listenFd, nullptr, nullptr,
                              SOCK_NONBLOCK | SOCK_CLOEXEC);
            if (c < 0) {
                return true;
            }
            clientFd = c;
            clientSource = instance.eventLoop().addIOEvent(
                clientFd, fcitx::IOEventFlag::In,
                [&](fcitx::EventSourceIO *, int fd, fcitx::IOEventFlags) {
                    char buf[4096];
                    for (;;) {
                        ssize_t n = ::recv(fd, buf, sizeof(buf), 0);
                        if (n > 0) {
                            serverBuf.append(
                                std::string_view(buf, static_cast<size_t>(n)));
                            std::string line;
                            while (serverBuf.popLine(line)) {
                                onServerCommand(line);
                            }
                        } else {
                            break;
                        }
                    }
                    return true;
                });
            return true;
        });

    // Watchdog so test_e2e can never hang indefinitely.
    auto watchdog = instance.eventLoop().addTimeEvent(
        CLOCK_MONOTONIC, fcitx::now(CLOCK_MONOTONIC) + 10'000'000, 0,
        [&](fcitx::EventSourceTime *, uint64_t) {
            std::cerr << "test_e2e TIMEOUT at step=" << step
                      << " clientFd=" << clientFd
                      << " cmds=" << state.receivedCommands.size()
                      << " commits=" << state.commits.size() << "\n";
            instance.exit();
            return true;
        });

    std::unique_ptr<fcitx::EventSourceTime> stepTimer;
    std::function<void(uint64_t)> advance;
    advance = [&](uint64_t delayMs) {
        stepTimer = instance.eventLoop().addTimeEvent(
            CLOCK_MONOTONIC, fcitx::now(CLOCK_MONOTONIC) + delayMs * 1000, 1000,
            [&](fcitx::EventSourceTime *, uint64_t) {
                if (step == 0) {
                    if (!testfrontend) {
                        testfrontend =
                            instance.addonManager().addon("testfrontend", true);
                        assert(testfrontend != nullptr);
                        assert(instance.addonManager().addon("lynxvoice",
                                                             true) != nullptr);
                    }
                    if (clientFd < 0) {
                        advance(50);
                        return true;
                    }
                    uuid1 = testfrontend->call<
                        fcitx::ITestFrontend::createInputContext>("app1");
                    auto *ic1 =
                        instance.inputContextManager().findByUUID(uuid1);
                    assert(ic1 != nullptr);
                    ic1->setCapabilityFlags(fcitx::CapabilityFlag::Preedit);
                    ic1->focusIn();
                    step = 1;
                    bool consumed =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_F8), false);
                    assert(consumed);
                    advance(50);
                } else if (step == 1) {
                    // Wayland key-repeat press WITHOUT KeyState::Repeat must be
                    // swallowed and must NOT double-fire start.
                    step = 2;
                    bool repeatConsumed =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_F8), false);
                    assert(repeatConsumed);
                    advance(50);
                } else if (step == 2) {
                    // Release F8 with Shift held (different modifier mask) must
                    // still stop recording cleanly.
                    step = 3;
                    bool consumed =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1,
                            fcitx::Key(FcitxKey_F8, fcitx::KeyState::Shift),
                            true);
                    assert(consumed);
                    // Rapid bounce press immediately after stop (< 200ms) must
                    // be ignored (no start command sent).
                    bool bounce =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_F8), false);
                    assert(bounce);
                    bool bounceRel =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_F8), true);
                    assert(bounceRel);
                    advance(250);
                } else if (step == 3) {
                    // Test Escape cancel (after debounce window).
                    step = 4;
                    bool p =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_F8), false);
                    assert(p);
                    bool esc =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_Escape), false);
                    assert(esc);
                    // Release F8 after Escape cancel.
                    bool rel =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_F8), true);
                    assert(rel);
                    advance(250);
                } else if (step == 4) {
                    // Test panel preedit fallback (no CapabilityFlag::Preedit)
                    uuid2 = testfrontend->call<
                        fcitx::ITestFrontend::createInputContext>("app2");
                    auto *ic2 =
                        instance.inputContextManager().findByUUID(uuid2);
                    assert(ic2 != nullptr);
                    ic2->setCapabilityFlags(fcitx::CapabilityFlags{});
                    ic2->focusIn();
                    step = 5;
                    bool p =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid2, fcitx::Key(FcitxKey_F8), false);
                    assert(p);
                    advance(50);
                } else if (step == 5) {
                    step = 6;
                    bool r =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid2, fcitx::Key(FcitxKey_F8), true);
                    assert(r);
                    advance(250);
                } else if (step == 6) {
                    // Test daemon-initiated state: "idle" mid-session resets
                    // active session & clears preedit.
                    auto *ic1 =
                        instance.inputContextManager().findByUUID(uuid1);
                    assert(ic1 != nullptr);
                    ic1->focusIn();
                    step = 7;
                    bool p =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_F8), false);
                    assert(p);
                    advance(50);
                } else if (step == 7) {
                    assert(!state.clientPreeditClearedAtEnd);
                    assert(!state.clientPreedits.empty() &&
                           state.clientPreedits.back() == "idle-will-clear");
                    step = 8;
                    sendLine(clientFd,
                             R"({"ev":"state","state":"idle","ts_us":13})"
                             "\n");
                    // Late final after idle must not commit.
                    sendLine(clientFd,
                             R"({"ev":"final","session_id":"s3","engine":"mock","pass":1,"text":"SHOULD-NOT-COMMIT","ts_us":14})"
                             "\n");
                    advance(50);
                } else if (step == 8) {
                    assert(state.clientPreeditClearedAtEnd);
                    // Release physical F8 after idle reset.
                    bool rel =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_F8), true);
                    assert(rel);
                    // Switch to Toggle mode for Enter-to-commit test.
                    auto *addon =
                        instance.addonManager().addon("lynxvoice", true);
                    assert(addon != nullptr);
                    fcitx::RawConfig cfg;
                    cfg.setValueByPath("TriggerMode", "Toggle");
                    cfg.setValueByPath("SocketPath", sockPath.string());
                    cfg.setValueByPath("Engine", "mock");
                    cfg.setValueByPath("ShowPreedit", "True");
                    cfg.setValueByPath("TriggerKey/0", "F8");
                    addon->setConfig(cfg);
                    step = 9;
                    advance(250);
                } else if (step == 9) {
                    step = 10;
                    bool p =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_F8), false);
                    assert(p);
                    // Repeat without KeyState::Repeat must NOT toggle off!
                    bool rep =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_F8), false);
                    assert(rep);
                    // Release F8 stays recording in Toggle mode.
                    bool rel =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_F8), true);
                    assert(rel);
                    advance(50);
                } else if (step == 10) {
                    // Enter stops & commits in Toggle mode.
                    step = 11;
                    bool enter =
                        testfrontend->call<fcitx::ITestFrontend::sendKeyEvent>(
                            uuid1, fcitx::Key(FcitxKey_Return), false);
                    assert(enter);
                    advance(50);
                } else {
                    instance.exit();
                }
                return true;
            });
    };
    (void)scheduleNext;
    advance(50);
    instance.exec();

    // Cleanup before assertions so temp dir never leaks on failure.
    clientSource.reset();
    acceptSource.reset();
    if (clientFd >= 0) {
        ::close(clientFd);
    }
    ::close(listenFd);
    fs::remove_all(tmpDir);

    // Verify client preedit updates (stale ignored, duplicate skipped, underline + clear)
    assert(state.clientPreedits.size() == 4);
    assert(state.clientPreedits[0] == "这个是频繁的");
    assert(state.clientPreedits[1] ==
           "这个是频繁的啊，不认识记下来，frequently");
    assert(state.clientPreedits[2] == "idle-will-clear");
    assert(state.clientPreedits[3] == "toggle-partial");
    assert(state.preeditWasUnderlined);
    assert(state.clientPreeditClearedAtEnd);

    // Verify panel preedit fallback + clear
    assert(state.panelPreedits.size() == 1);
    assert(state.panelPreedits[0] == "panel-preedit");
    assert(state.panelPreeditClearedAtEnd);

    // Verify final commits (exactly 3 — Escape cancelled, stale s0, and idle s3 produced none!)
    assert(state.commits.size() == 3);
    assert(state.commits[0] ==
           "这个是频繁的啊，不认识记下来，frequently，频繁的。");
    assert(state.commits[1] == "panel-final");
    assert(state.commits[2] == "toggle-final");

    // Verify protocol commands sent
    assert(state.receivedCommands.size() == 9);
    assert(state.receivedCommands[0] ==
           R"({"cmd":"start","mode":"ptt","engine":"mock"})");
    assert(state.receivedCommands[1] == R"({"cmd":"stop"})");
    assert(state.receivedCommands[2] ==
           R"({"cmd":"start","mode":"ptt","engine":"mock"})");
    assert(state.receivedCommands[3] == R"({"cmd":"cancel"})");
    assert(state.receivedCommands[4] ==
           R"({"cmd":"start","mode":"ptt","engine":"mock"})");
    assert(state.receivedCommands[5] == R"({"cmd":"stop"})");
    assert(state.receivedCommands[6] ==
           R"({"cmd":"start","mode":"ptt","engine":"mock"})");
    assert(state.receivedCommands[7] ==
           R"({"cmd":"start","mode":"ptt","engine":"mock"})");
    assert(state.receivedCommands[8] == R"({"cmd":"stop"})");

    std::cout << "test_e2e: ALL PASSED (" << state.commits.size()
              << " commits, " << state.clientPreedits.size()
              << " client preedits, " << state.panelPreedits.size()
              << " panel preedit, repeat/mod-release/debounce/idle/stale/"
                 "toggle-enter/cancel verified)\n";
    return 0;
}
