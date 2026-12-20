#pragma once

#include "ndjson.h"

#include <cstdint>
#include <memory>
#include <string>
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

FCITX_CONFIGURATION(
    LynxVoiceConfig,
    fcitx::KeyListOption triggerKey{
        this,
        "TriggerKey",
        "Trigger Key",
        {fcitx::Key("F8")},
        fcitx::KeyListConstrain(
            {fcitx::KeyConstrainFlag::AllowModifierOnly,
             fcitx::KeyConstrainFlag::AllowModifierLess})};
    fcitx::Option<LynxVoiceTriggerMode> triggerMode{
        this, "TriggerMode", "Trigger Mode", LynxVoiceTriggerMode::Hold};
    fcitx::Option<std::string> socketPath{
        this, "SocketPath", "Daemon Socket Path (empty = default)", ""};
    fcitx::Option<std::string> engine{this, "Engine", "ASR Engine", "xasr"};
    fcitx::Option<bool> showPreedit{
        this, "ShowPreedit", "Show Streaming Preedit", true};);

class LynxVoiceAddon final : public fcitx::AddonInstance {
public:
    explicit LynxVoiceAddon(fcitx::Instance *instance);
    ~LynxVoiceAddon() override;

    void reloadConfig() override;
    const fcitx::Configuration *getConfig() const override { return &config_; }
    void setConfig(const fcitx::RawConfig &config) override;

private:
    std::string resolvedSocketPath() const;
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
    std::vector<std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>>>
        eventHandlers_;

    int fd_ = -1;
    bool connecting_ = false;
    bool connected_ = false;
    bool loggedDisconnect_ = false;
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
