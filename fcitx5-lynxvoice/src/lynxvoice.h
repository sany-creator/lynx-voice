#pragma once

#include "ndjson.h"

#include <cstdint>
#include <cstdlib>
#include <memory>
#include <string>
#include <unistd.h>
#include <vector>

#include <fcitx-config/configuration.h>
#include <fcitx-config/enum.h>
#include <fcitx-config/option.h>
#include <fcitx-utils/eventloopinterface.h>
#include <fcitx-utils/handlertable.h>
#include <fcitx-utils/trackableobject.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addoninstance.h>
#include <fcitx/instance.h>

namespace lynxvoice {

FCITX_CONFIG_ENUM(LynxVoiceTriggerMode, Hold, Toggle);

inline bool isInPath(const char *name) {
    const char *pathEnv = std::getenv("PATH");
    if (!pathEnv || pathEnv[0] == '\0') {
        return false;
    }
    std::string dirs(pathEnv);
    size_t start = 0;
    while (start <= dirs.size()) {
        size_t sep = dirs.find(':', start);
        std::string dir = (sep == std::string::npos)
                              ? dirs.substr(start)
                              : dirs.substr(start, sep - start);
        if (!dir.empty()) {
            std::string candidate = dir + "/" + name;
            if (::access(candidate.c_str(), X_OK) == 0) {
                return true;
            }
        }
        if (sep == std::string::npos) {
            break;
        }
        start = sep + 1;
    }
    return false;
}

inline std::string resolveLynxVoiceBin() {
    // 1. Explicit override via environment variable.
    if (const char *overrideBin = std::getenv("LYNX_VOICE_BIN");
        overrideBin && overrideBin[0] != '\0') {
        return std::string(overrideBin);
    }
    // 2. Prefer bare command name when discoverable via $PATH (no hardcoded user path).
    if (isInPath("lynx-voice")) {
        return "lynx-voice";
    }
    // 3. Fallback for minimal GUI environments whose $PATH omits user bin dirs.
    if (const char *xdgBin = std::getenv("XDG_BIN_HOME");
        xdgBin && xdgBin[0] != '\0') {
        std::string path = std::string(xdgBin) + "/lynx-voice";
        if (::access(path.c_str(), X_OK) == 0) {
            return path;
        }
    }
    if (const char *home = std::getenv("HOME"); home && home[0] != '\0') {
        std::string path = std::string(home) + "/.local/bin/lynx-voice";
        if (::access(path.c_str(), X_OK) == 0) {
            return path;
        }
    }
    return "lynx-voice";
}

inline std::string resolveSettingsCommand() {
    return resolveLynxVoiceBin() + " settings";
}

// Exposed to `fcitx5-configtool` so users jump straight into LynxVoice's own Settings panel
// instead of seeing a duplicate auto-generated form.
FCITX_CONFIGURATION(
    LynxVoiceConfigUi,
    fcitx::ExternalOption openSettings{
        this, "OpenSettings", "打开 LynxVoice 设置", resolveSettingsCommand()};);

// Internal persistent configuration backing `~/.config/fcitx5/conf/lynxvoice.conf`.
FCITX_CONFIGURATION(
    LynxVoiceConfig,
    fcitx::KeyListOption triggerKey{
        this,
        "TriggerKey",
        "语音快捷键",
        {fcitx::Key("F8")},
        fcitx::KeyListConstrain(
            {fcitx::KeyConstrainFlag::AllowModifierOnly,
             fcitx::KeyConstrainFlag::AllowModifierLess})};
    fcitx::Option<LynxVoiceTriggerMode> triggerMode{
        this, "TriggerMode", "触发方式", LynxVoiceTriggerMode::Hold};
    fcitx::Option<std::string> socketPath{
        this, "SocketPath", "服务地址（留空使用默认）", ""};
    fcitx::Option<std::string> engine{this, "Engine", "识别引擎（doubao）", "doubao"};
    fcitx::Option<bool> showPreedit{
        this, "ShowPreedit", "边说边在光标处显示文字", true};);

class LynxVoiceAddon final : public fcitx::AddonInstance {
public:
    explicit LynxVoiceAddon(fcitx::Instance *instance);
    ~LynxVoiceAddon() override;

    void reloadConfig() override;
    const fcitx::Configuration *getConfig() const override { return &configUi_; }
    void setConfig(const fcitx::RawConfig &config) override;

private:
    std::string resolvedSocketPath() const;
    void maybeAutostartDaemon();
    void connectSocket();
    void disconnectSocket(bool reconnect);
    void scheduleReconnect();
    void updateIOFlags();
    void enqueueCommand(std::string line);
    bool onIOEvent(int fd, fcitx::IOEventFlags flags);
    void handleRead();
    void handleWrite();

    void handleVoiceEvent(const VoiceEvent &ev);
    void handleKeyEvent(fcitx::KeyEvent &event);
    bool matchesTriggerPress(const fcitx::KeyEvent &event) const;
    bool matchesTriggerRelease(const fcitx::KeyEvent &event) const;

    void startCapture(fcitx::InputContext *ic);
    void stopCapture();
    void cancelCapture(bool clearUi);
    void armFinalWatchdog();
    void updatePreedit(fcitx::InputContext *ic, const std::string &text);
    void clearPreedit(fcitx::InputContext *ic);
    void resetSession(bool clearUi);

    fcitx::Instance *instance_;
    LynxVoiceConfig config_;
    LynxVoiceConfigUi configUi_;
    std::vector<std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>>>
        eventHandlers_;

    int fd_ = -1;
    bool connecting_ = false;
    bool connected_ = false;
    bool loggedDisconnect_ = false;
    bool autostartAttempted_ = false;
    int reconnectAttempt_ = 0;
    std::unique_ptr<fcitx::EventSourceIO> ioEvent_;
    std::unique_ptr<fcitx::EventSourceTime> reconnectTimer_;
    std::unique_ptr<fcitx::EventSourceTime> finalWatchdogTimer_;
    LineBuffer readBuf_;
    std::string writeBuf_;

    fcitx::TrackableObjectReference<fcitx::InputContext> activeIc_;
    std::string activeSessionId_;
    std::string lastPreeditText_;
    bool recording_ = false;
    bool awaitingFinal_ = false;
    bool swallowRelease_ = false;
    bool triggerDown_ = false;
    uint64_t lastTriggerPressUs_ = 0;
    bool preeditInClient_ = false;
    bool preeditVisible_ = false;
};

class LynxVoiceAddonFactory final : public fcitx::AddonFactory {
public:
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override;
};

} // namespace lynxvoice
