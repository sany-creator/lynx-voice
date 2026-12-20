#include "lynxvoice.h"

#include <algorithm>
#include <cerrno>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

#include <fcitx-config/iniparser.h>
#include <fcitx-utils/event.h>
#include <fcitx-utils/log.h>
#include <fcitx-utils/standardpaths.h>
#include <fcitx/addonmanager.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputpanel.h>
#include <fcitx/text.h>

namespace lynxvoice {

namespace {
constexpr const char *kConfigPath = "conf/lynxvoice.conf";
constexpr uint64_t kBackoffUsec[] = {500'000, 1'000'000, 2'000'000, 5'000'000};
constexpr uint64_t kTriggerDebounceUsec = 200'000;
constexpr uint64_t kAwaitingFinalTimeoutUsec = 5'000'000;
constexpr size_t kMaxWriteBuf = 64 * 1024;

uint64_t nowSteadyUs() {
    using namespace std::chrono;
    return static_cast<uint64_t>(
        duration_cast<microseconds>(steady_clock::now().time_since_epoch())
            .count());
}
} // namespace

LynxVoiceAddon::LynxVoiceAddon(fcitx::Instance *instance)
    : instance_(instance) {
    reloadConfig();

    eventHandlers_.emplace_back(
        instance_->watchEvent(fcitx::EventType::InputContextKeyEvent,
                              fcitx::EventWatcherPhase::PreInputMethod,
                              [this](fcitx::Event &event) {
                                  handleKeyEvent(
                                      static_cast<fcitx::KeyEvent &>(event));
                              }));

    auto onLeave = [this](fcitx::Event &event) {
        auto *ic = static_cast<fcitx::InputContextEvent &>(event).inputContext();
        if (!activeIc_.isValid()) {
            triggerDown_ = false;
            swallowRelease_ = false;
            return;
        }
        if (activeIc_.get() != ic) {
            return;
        }
        triggerDown_ = false;
        swallowRelease_ = false;
        if (recording_) {
            cancelCapture(true);
        } else {
            resetSession(true);
        }
    };

    eventHandlers_.emplace_back(instance_->watchEvent(
        fcitx::EventType::InputContextFocusOut,
        fcitx::EventWatcherPhase::Default, onLeave));
    eventHandlers_.emplace_back(instance_->watchEvent(
        fcitx::EventType::InputContextInputMethodDeactivated,
        fcitx::EventWatcherPhase::Default, onLeave));
    eventHandlers_.emplace_back(instance_->watchEvent(
        fcitx::EventType::InputContextReset, fcitx::EventWatcherPhase::Default,
        [this](fcitx::Event &event) {
            auto *ic =
                static_cast<fcitx::InputContextEvent &>(event).inputContext();
            if (!activeIc_.isValid()) {
                triggerDown_ = false;
                swallowRelease_ = false;
                return;
            }
            if (activeIc_.get() != ic) {
                return;
            }
            triggerDown_ = false;
            swallowRelease_ = false;
            if (recording_) {
                cancelCapture(true);
            } else {
                clearPreedit(ic);
            }
        }));

    connectSocket();
}

LynxVoiceAddon::~LynxVoiceAddon() {
    resetSession(true);
    disconnectSocket(false);
}

void LynxVoiceAddon::reloadConfig() {
    const std::string prevSock = resolvedSocketPath();
    fcitx::readAsIni(config_, fcitx::StandardPathsType::PkgConfig, kConfigPath);
    if (resolvedSocketPath() != prevSock && (fd_ >= 0 || reconnectTimer_)) {
        disconnectSocket(true);
    }
}

void LynxVoiceAddon::setConfig(const fcitx::RawConfig &config) {
    // `getConfig()` intentionally exposes only the ExternalOption launcher button; ignore empty
    // saves so `fcitx5-configtool` never clobbers `lynxvoice.conf`.
    if (!config.hasSubItems()) {
        return;
    }
    const std::string prevSock = resolvedSocketPath();
    config_.load(config, true);
    fcitx::safeSaveAsIni(config_, fcitx::StandardPathsType::PkgConfig,
                         kConfigPath);
    if (resolvedSocketPath() != prevSock) {
        disconnectSocket(true);
    }
}

std::string LynxVoiceAddon::resolvedSocketPath() const {
    const std::string &configured = config_.socketPath.value();
    if (!configured.empty()) {
        return configured;
    }
    const char *runtimeDir = std::getenv("XDG_RUNTIME_DIR");
    if (runtimeDir && runtimeDir[0] != '\0') {
        return std::string(runtimeDir) + "/lynx-voice.sock";
    }
    return "/tmp/lynx-voice.sock";
}

void LynxVoiceAddon::maybeAutostartDaemon() {
    if (autostartAttempted_) {
        return;
    }
    autostartAttempted_ = true;

    // Only auto-start the default local daemon; leave custom SocketPath overrides alone.
    if (!config_.socketPath.value().empty()) {
        return;
    }
    if (const char *disable = std::getenv("LYNX_VOICE_NO_AUTOSTART");
        disable && disable[0] != '\0') {
        return;
    }

    const std::string bin = resolveLynxVoiceBin();
    FCITX_INFO() << "lynxvoice: ensuring voice-daemon via " << bin << " ensure";

    // Double-fork so `lynx-voice ensure` runs detached in its own session with zero zombies
    // and never blocks fcitx5's event loop.
    const pid_t mid = ::fork();
    if (mid < 0) {
        FCITX_WARN() << "lynxvoice: fork failed while auto-starting daemon: "
                     << std::strerror(errno);
        return;
    }
    if (mid == 0) {
        ::setsid();
        const pid_t leaf = ::fork();
        if (leaf == 0) {
            const int devnull = ::open("/dev/null", O_RDWR | O_CLOEXEC);
            if (devnull >= 0) {
                ::dup2(devnull, STDIN_FILENO);
                ::dup2(devnull, STDOUT_FILENO);
                ::dup2(devnull, STDERR_FILENO);
                if (devnull > STDERR_FILENO) {
                    ::close(devnull);
                }
            }
            char arg0[] = "lynx-voice";
            char arg1[] = "ensure";
            char *argv[] = {arg0, arg1, nullptr};
            ::execvp(bin.c_str(), argv);
            ::_exit(127);
        }
        ::_exit(0);
    }
    int status = 0;
    while (::waitpid(mid, &status, 0) < 0 && errno == EINTR) {
    }
}

void LynxVoiceAddon::connectSocket() {
    if (fd_ >= 0) {
        return;
    }
    reconnectTimer_.reset();

    const std::string path = resolvedSocketPath();
    struct sockaddr_un addr {};
    if (path.size() >= sizeof(addr.sun_path)) {
        if (!loggedDisconnect_) {
            FCITX_ERROR() << "lynxvoice: socket path too long: " << path;
            loggedDisconnect_ = true;
        }
        return;
    }

    int fd = ::socket(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (fd < 0) {
        scheduleReconnect();
        return;
    }

    addr.sun_family = AF_UNIX;
    std::memcpy(addr.sun_path, path.c_str(), path.size() + 1);

    const int rc = ::connect(
        fd, reinterpret_cast<const struct sockaddr *>(&addr), sizeof(addr));
    if (rc < 0 && errno != EINPROGRESS && errno != EAGAIN) {
        if (errno == ENOENT || errno == ECONNREFUSED) {
            maybeAutostartDaemon();
        }
        if (!loggedDisconnect_) {
            FCITX_INFO() << "lynxvoice: waiting for voice-daemon at " << path
                         << " (" << std::strerror(errno) << ")";
            loggedDisconnect_ = true;
        }
        ::close(fd);
        scheduleReconnect();
        return;
    }

    fd_ = fd;
    connecting_ = (rc < 0);
    connected_ = (rc == 0);
    readBuf_.clear();

    if (connected_) {
        autostartAttempted_ = true;
        reconnectAttempt_ = 0;
        loggedDisconnect_ = false;
        FCITX_INFO() << "lynxvoice: connected to " << path;
    }

    fcitx::IOEventFlags flags = fcitx::IOEventFlag::In;
    if (connecting_ || !writeBuf_.empty()) {
        flags |= fcitx::IOEventFlag::Out;
    }
    ioEvent_ = instance_->eventLoop().addIOEvent(
        fd_, flags, [this](fcitx::EventSourceIO *, int fd, fcitx::IOEventFlags f) {
            return onIOEvent(fd, f);
        });
}

void LynxVoiceAddon::disconnectSocket(bool reconnect) {
    ioEvent_.reset();
    if (fd_ >= 0) {
        ::close(fd_);
        fd_ = -1;
    }
    connecting_ = false;
    connected_ = false;
    readBuf_.clear();
    writeBuf_.clear();
    if (recording_ || awaitingFinal_ || preeditVisible_) {
        resetSession(true);
    }
    if (reconnect) {
        scheduleReconnect();
    } else {
        reconnectTimer_.reset();
    }
}

void LynxVoiceAddon::scheduleReconnect() {
    if (reconnectTimer_) {
        return;
    }
    const size_t idx = std::min(static_cast<size_t>(reconnectAttempt_),
                                std::size(kBackoffUsec) - 1);
    const uint64_t delay = kBackoffUsec[idx];
    if (reconnectAttempt_ < static_cast<int>(std::size(kBackoffUsec))) {
        ++reconnectAttempt_;
    }
    reconnectTimer_ = instance_->eventLoop().addTimeEvent(
        CLOCK_MONOTONIC, fcitx::now(CLOCK_MONOTONIC) + delay, 0,
        [this](fcitx::EventSourceTime *, uint64_t) {
            reconnectTimer_.reset();
            connectSocket();
            return true;
        });
}

void LynxVoiceAddon::updateIOFlags() {
    if (!ioEvent_) {
        return;
    }
    fcitx::IOEventFlags flags = fcitx::IOEventFlag::In;
    if (connecting_ || !writeBuf_.empty()) {
        flags |= fcitx::IOEventFlag::Out;
    }
    ioEvent_->setEvents(flags);
}

void LynxVoiceAddon::enqueueCommand(std::string line) {
    if (writeBuf_.size() + line.size() > kMaxWriteBuf) {
        writeBuf_.clear();
    }
    writeBuf_.append(line);
    if (fd_ < 0) {
        connectSocket();
    }
    if (connected_) {
        handleWrite();
    }
    updateIOFlags();
}

bool LynxVoiceAddon::onIOEvent(int /*fd*/, fcitx::IOEventFlags flags) {
    if (flags.test(fcitx::IOEventFlag::Out)) {
        if (connecting_) {
            int err = 0;
            socklen_t len = sizeof(err);
            if (::getsockopt(fd_, SOL_SOCKET, SO_ERROR, &err, &len) < 0 ||
                err != 0) {
                disconnectSocket(true);
                return true;
            }
            connecting_ = false;
            connected_ = true;
            reconnectAttempt_ = 0;
            loggedDisconnect_ = false;
            FCITX_INFO() << "lynxvoice: connected to " << resolvedSocketPath();
        }
        handleWrite();
        if (fd_ < 0) {
            return true;
        }
    }
    if (flags.test(fcitx::IOEventFlag::In)) {
        handleRead();
        if (fd_ < 0) {
            return true;
        }
    }
    if (flags.test(fcitx::IOEventFlag::Err) ||
        flags.test(fcitx::IOEventFlag::Hup)) {
        if (!loggedDisconnect_) {
            FCITX_INFO() << "lynxvoice: daemon disconnected; retrying";
            loggedDisconnect_ = true;
        }
        disconnectSocket(true);
        return true;
    }
    updateIOFlags();
    return true;
}

void LynxVoiceAddon::handleWrite() {
    while (fd_ >= 0 && !writeBuf_.empty()) {
        const ssize_t n =
            ::send(fd_, writeBuf_.data(), writeBuf_.size(), MSG_NOSIGNAL);
        if (n > 0) {
            writeBuf_.erase(0, static_cast<size_t>(n));
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            break;
        } else {
            disconnectSocket(true);
            return;
        }
    }
}

void LynxVoiceAddon::handleRead() {
    char buf[4096];
    for (;;) {
        const ssize_t n = ::recv(fd_, buf, sizeof(buf), 0);
        if (n > 0) {
            readBuf_.append(std::string_view(buf, static_cast<size_t>(n)));
            std::string line;
            while (readBuf_.popLine(line)) {
                if (line.empty()) {
                    continue;
                }
                VoiceEvent ev;
                if (parseVoiceEvent(line, ev)) {
                    handleVoiceEvent(ev);
                } else {
                    FCITX_DEBUG() << "lynxvoice: ignoring malformed JSON line";
                }
            }
        } else if (n == 0) {
            if (!loggedDisconnect_) {
                FCITX_INFO() << "lynxvoice: daemon closed socket; retrying";
                loggedDisconnect_ = true;
            }
            disconnectSocket(true);
            return;
        } else if (errno == EINTR) {
            continue;
        } else if (errno == EAGAIN || errno == EWOULDBLOCK) {
            return;
        } else {
            disconnectSocket(true);
            return;
        }
    }
}

void LynxVoiceAddon::handleVoiceEvent(const VoiceEvent &ev) {
    auto *ic = activeIc_.get();
    switch (ev.type) {
    case VoiceEventType::Partial:
        if (!ic || !awaitingFinal_) {
            return;
        }
        if (!ev.sessionId.empty()) {
            if (!activeSessionId_.empty() &&
                ev.sessionId != activeSessionId_) {
                FCITX_DEBUG() << "lynxvoice: ignoring stale partial for "
                              << ev.sessionId << " (active: "
                              << activeSessionId_ << ")";
                return;
            }
            if (activeSessionId_.empty()) {
                activeSessionId_ = ev.sessionId;
            }
        }
        if (!config_.showPreedit.value()) {
            return;
        }
        updatePreedit(ic, ev.text);
        break;
    case VoiceEventType::Final:
        if (!ev.sessionId.empty() && !activeSessionId_.empty() &&
            ev.sessionId != activeSessionId_) {
            FCITX_DEBUG() << "lynxvoice: ignoring stale final for "
                          << ev.sessionId << " (active: " << activeSessionId_
                          << ")";
            return;
        }
        if (!ic || !awaitingFinal_) {
            resetSession(false);
            return;
        }
        clearPreedit(ic);
        if (!ev.text.empty()) {
            ic->commitString(ev.text);
        }
        resetSession(false);
        break;
    case VoiceEventType::Error:
        if (!ev.fallback.empty()) {
            // Non-fatal fallback notification.
            FCITX_INFO() << "lynxvoice: fallback to " << ev.fallback << " ("
                         << ev.code << ")";
            return;
        }
        if (!ev.sessionId.empty() && !activeSessionId_.empty() &&
            ev.sessionId != activeSessionId_) {
            FCITX_DEBUG() << "lynxvoice: ignoring stale error for "
                          << ev.sessionId << " (active: " << activeSessionId_
                          << ")";
            return;
        }
        FCITX_WARN() << "lynxvoice: daemon error " << ev.code << ": "
                     << ev.message;
        resetSession(true);
        break;
    case VoiceEventType::State:
        if (ev.state == "recording") {
            if ((recording_ || awaitingFinal_) && !ev.sessionId.empty()) {
                activeSessionId_ = ev.sessionId;
            }
        } else if (ev.state == "error" || ev.state == "idle") {
            resetSession(true);
        }
        break;
    case VoiceEventType::AudioLevel:
    case VoiceEventType::Status:
    case VoiceEventType::Unknown:
        break;
    }
}

bool LynxVoiceAddon::matchesTriggerPress(const fcitx::KeyEvent &event) const {
    const auto &keys = config_.triggerKey.value();
    if (event.checkKeyList(keys)) {
        return true;
    }
    for (const auto &k : keys) {
        if (k.isModifier() && event.rawKey().sym() == k.sym()) {
            return true;
        }
    }
    return false;
}

bool LynxVoiceAddon::matchesTriggerRelease(const fcitx::KeyEvent &event) const {
    const auto &keys = config_.triggerKey.value();
    if (event.checkKeyList(keys)) {
        return true;
    }
    for (const auto &k : keys) {
        if (k.isModifier()) {
            if (event.rawKey().sym() == k.sym() ||
                event.key().isReleaseOfModifier(k)) {
                return true;
            }
        } else if (event.rawKey().sym() == k.sym()) {
            return true;
        }
    }
    return false;
}

void LynxVoiceAddon::handleKeyEvent(fcitx::KeyEvent &event) {
    auto *ic = event.inputContext();
    if (!ic) {
        return;
    }

    const auto mode = config_.triggerMode.value();

    if (recording_ && !event.isRelease()) {
        if (event.key().check(fcitx::Key(FcitxKey_Escape))) {
            cancelCapture(true);
            event.filterAndAccept();
            return;
        }
        if (mode == LynxVoiceTriggerMode::Toggle &&
            (event.key().check(fcitx::Key(FcitxKey_Return)) ||
             event.key().check(fcitx::Key(FcitxKey_KP_Enter)))) {
            stopCapture();
            event.filterAndAccept();
            return;
        }
    }

    const bool isRepeat =
        event.origKey().states().test(fcitx::KeyState::Repeat);

    if (!event.isRelease()) {
        if (!matchesTriggerPress(event)) {
            return;
        }
        if (triggerDown_) {
            event.filterAndAccept();
            return;
        }
        if (isRepeat) {
            if (recording_ || swallowRelease_) {
                event.filterAndAccept();
            }
            return;
        }
        const uint64_t nowUs = nowSteadyUs();
        if (lastTriggerPressUs_ != 0 &&
            (nowUs - lastTriggerPressUs_) < kTriggerDebounceUsec) {
            swallowRelease_ = true;
            event.filterAndAccept();
            return;
        }
        lastTriggerPressUs_ = nowUs;
        triggerDown_ = true;
        if (mode == LynxVoiceTriggerMode::Hold) {
            if (!recording_) {
                startCapture(ic);
            }
            swallowRelease_ = true;
            event.filterAndAccept();
        } else {
            if (!recording_) {
                startCapture(ic);
            } else {
                stopCapture();
            }
            swallowRelease_ = true;
            event.filterAndAccept();
        }
        return;
    }

    if (!matchesTriggerRelease(event)) {
        return;
    }
    triggerDown_ = false;
    if (mode == LynxVoiceTriggerMode::Hold && recording_) {
        stopCapture();
        swallowRelease_ = false;
        event.filterAndAccept();
    } else if (swallowRelease_) {
        swallowRelease_ = false;
        event.filterAndAccept();
    }
}

void LynxVoiceAddon::startCapture(fcitx::InputContext *ic) {
    if (!connected_) {
        FCITX_INFO() << "lynxvoice: daemon offline; reconnecting instead of "
                        "starting capture";
        connectSocket();
        return;
    }
    if (preeditVisible_ || awaitingFinal_) {
        resetSession(true);
    }
    activeIc_ = ic->watch();
    recording_ = true;
    awaitingFinal_ = true;
    lastTriggerPressUs_ = nowSteadyUs();
    enqueueCommand(encodeStartCommand("ptt", config_.engine.value()));
}

void LynxVoiceAddon::stopCapture() {
    recording_ = false;
    lastTriggerPressUs_ = nowSteadyUs();
    armFinalWatchdog();
    enqueueCommand(encodeStopCommand());
}

void LynxVoiceAddon::armFinalWatchdog() {
    finalWatchdogTimer_ = instance_->eventLoop().addTimeEvent(
        CLOCK_MONOTONIC,
        fcitx::now(CLOCK_MONOTONIC) + kAwaitingFinalTimeoutUsec, 0,
        [this](fcitx::EventSourceTime *, uint64_t) {
            finalWatchdogTimer_.reset();
            if (awaitingFinal_) {
                FCITX_WARN() << "lynxvoice: timed out waiting for final "
                                "event; resetting session";
                resetSession(true);
            }
            return true;
        });
}

void LynxVoiceAddon::cancelCapture(bool clearUi) {
    enqueueCommand(encodeCancelCommand());
    resetSession(clearUi);
}

void LynxVoiceAddon::updatePreedit(fcitx::InputContext *ic,
                                   const std::string &str) {
    if (str.empty()) {
        clearPreedit(ic);
        return;
    }
    const bool useClient =
        ic->capabilityFlags().test(fcitx::CapabilityFlag::Preedit);
    if (preeditVisible_ && preeditInClient_ == useClient &&
        str == lastPreeditText_) {
        return;
    }
    fcitx::Text text(str, fcitx::TextFormatFlag::Underline);
    text.setCursor(static_cast<int>(str.size()));

    if (preeditVisible_ && preeditInClient_ != useClient) {
        clearPreedit(ic);
    }
    if (useClient) {
        ic->inputPanel().setClientPreedit(text);
        ic->updatePreedit();
    } else {
        ic->inputPanel().setPreedit(text);
        ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
    }
    preeditInClient_ = useClient;
    preeditVisible_ = true;
    lastPreeditText_ = str;
}

void LynxVoiceAddon::clearPreedit(fcitx::InputContext *ic) {
    lastPreeditText_.clear();
    if (!preeditVisible_ || !ic) {
        preeditVisible_ = false;
        return;
    }
    if (preeditInClient_) {
        ic->inputPanel().setClientPreedit(fcitx::Text());
        ic->updatePreedit();
    } else {
        ic->inputPanel().setPreedit(fcitx::Text());
        ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
    }
    preeditVisible_ = false;
}

void LynxVoiceAddon::resetSession(bool clearUi) {
    finalWatchdogTimer_.reset();
    if (clearUi) {
        clearPreedit(activeIc_.get());
    }
    lastPreeditText_.clear();
    activeSessionId_.clear();
    recording_ = false;
    awaitingFinal_ = false;
    activeIc_.unwatch();
}

fcitx::AddonInstance *LynxVoiceAddonFactory::create(
    fcitx::AddonManager *manager) {
    return new LynxVoiceAddon(manager->instance());
}

} // namespace lynxvoice

FCITX_ADDON_FACTORY_V2(lynxvoice, lynxvoice::LynxVoiceAddonFactory)
