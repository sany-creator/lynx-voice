#include "ndjson.h"

#include <cassert>
#include <cmath>
#include <iostream>
#include <string>

using namespace lynxvoice;

static void testEncodeCommands() {
    assert(encodeStartCommand("ptt", "xasr") ==
           R"({"cmd":"start","mode":"ptt","engine":"xasr"})" "\n");
    assert(encodeStartCommand("ptt", "a\"b\\c\n") ==
           R"({"cmd":"start","mode":"ptt","engine":"a\"b\\c\n"})" "\n");
    assert(encodeStopCommand() == R"({"cmd":"stop"})" "\n");
    assert(encodeCancelCommand() == R"({"cmd":"cancel"})" "\n");
    assert(encodeStatusCommand() == R"({"cmd":"status"})" "\n");
}

static void testParseAllEventTypes() {
    VoiceEvent ev;

    // state
    assert(parseVoiceEvent(
        R"({"ev":"state","state":"recording","session_id":"s1","ts_us":12345})",
        ev));
    assert(ev.type == VoiceEventType::State);
    assert(ev.state == "recording");
    assert(ev.sessionId == "s1");
    assert(ev.tsUs == 12345);

    // partial with UTF-8 CJK + English
    assert(parseVoiceEvent(
        R"({"ev":"partial","session_id":"s1","engine":"xasr","pass":1,"text":"这个是频繁的啊，frequently","ts_us":23456})",
        ev));
    assert(ev.type == VoiceEventType::Partial);
    assert(ev.sessionId == "s1");
    assert(ev.engine == "xasr");
    assert(ev.pass == 1);
    assert(ev.text == "这个是频繁的啊，frequently");
    assert(ev.tsUs == 23456);

    // final with metrics and escaped quotes + unicode escape
    assert(parseVoiceEvent(
        R"({"ev":"final","session_id":"s1","engine":"xasr","pass":2,"text":"say \"hi\" \u9891\u7e41\uD83D\uDE00","metrics":{"cold_start_ms":1.2,"ttfp_ms":420.5,"end_to_final_ms":31.4,"audio_dur_ms":4690.0,"rtf":0.035,"tail_pad_ms":800},"ts_us":999})",
        ev));
    assert(ev.type == VoiceEventType::Final);
    assert(ev.pass == 2);
    assert(ev.text == "say \"hi\" 频繁😀");
    assert(ev.metrics.coldStartMs.has_value());
    assert(std::fabs(*ev.metrics.coldStartMs - 1.2) < 1e-6);
    assert(std::fabs(*ev.metrics.ttfpMs - 420.5) < 1e-6);
    assert(std::fabs(*ev.metrics.endToFinalMs - 31.4) < 1e-6);
    assert(std::fabs(*ev.metrics.audioDurMs - 4690.0) < 1e-6);

    // error with optional null fields and fallback
    assert(parseVoiceEvent(
        R"({"ev":"error","session_id":"s1","code":"cloud_unavailable","message":"offline","fallback":"xasr","ts_us":5})",
        ev));
    assert(ev.type == VoiceEventType::Error);
    assert(ev.code == "cloud_unavailable");
    assert(ev.message == "offline");
    assert(ev.fallback == "xasr");

    assert(parseVoiceEvent(
        R"({"ev":"error","session_id":null,"code":"mic_fail","message":null,"fallback":null,"ts_us":6})",
        ev));
    assert(ev.type == VoiceEventType::Error);
    assert(ev.sessionId.empty());
    assert(ev.code == "mic_fail");
    assert(ev.message.empty());
    assert(ev.fallback.empty());

    // audio_level
    assert(parseVoiceEvent(
        R"({"ev":"audio_level","session_id":"s1","rms":0.25,"vad":true,"ts_us":7})",
        ev));
    assert(ev.type == VoiceEventType::AudioLevel);
    assert(std::fabs(ev.rms - 0.25) < 1e-6);
    assert(ev.vad);

    // status with extra fields
    assert(parseVoiceEvent(
        R"({"ev":"status","state":"idle","active_session_id":null,"engine":"xasr","commit_mode":"dry-run","resident_xasr":true,"cloud_pool_state":"cold","uptime_ms":500,"sessions_completed":3,"ts_us":8})",
        ev));
    assert(ev.type == VoiceEventType::Status);
    assert(ev.state == "idle");
    assert(ev.engine == "xasr");

    // unknown event type still parses cleanly
    assert(parseVoiceEvent(R"({"ev":"future_event","payload":[1,2,{"a":"b"}]})",
                           ev));
    assert(ev.type == VoiceEventType::Unknown);
}

static void testMalformedLinesRejected() {
    VoiceEvent ev;
    assert(!parseVoiceEvent("", ev));
    assert(!parseVoiceEvent("{}", ev));
    assert(!parseVoiceEvent("not json", ev));
    assert(!parseVoiceEvent(R"({"ev":"partial","text":"unterminated)", ev));
    assert(!parseVoiceEvent(R"({"ev":"partial","text":"bad \x escape"})", ev));
    assert(!parseVoiceEvent(R"({"ev":"partial","text":"\uD800"})", ev));
    assert(!parseVoiceEvent(R"({"ev":"partial","text":"\uDC00"})", ev));
    assert(!parseVoiceEvent(R"({"ev":"partial","pass":-1})", ev));
    assert(!parseVoiceEvent(R"({"ev":"partial"} trailing)", ev));
    assert(!parseVoiceEvent(R"({"state":"idle"})", ev));
    assert(!parseVoiceEvent(std::string("{\"ev\":\"partial\",\"text\":\"raw\nctrl\"}"), ev));
}

static void testLineBufferPartialReads() {
    LineBuffer buf;
    std::string line;

    buf.append(R"({"ev":"par)");
    assert(!buf.popLine(line));
    buf.append(R"(tial","text":"你)");
    assert(!buf.popLine(line));
    buf.append("好\"}\r\n{\"ev\":\"stop\"}\n");

    assert(buf.popLine(line));
    assert(line == R"({"ev":"partial","text":"你好"})");

    VoiceEvent ev;
    assert(parseVoiceEvent(line, ev));
    assert(ev.type == VoiceEventType::Partial);
    assert(ev.text == "你好");

    assert(buf.popLine(line));
    assert(line == R"({"ev":"stop"})");
    assert(!buf.popLine(line));
}

int main() {
    testEncodeCommands();
    testParseAllEventTypes();
    testMalformedLinesRejected();
    testLineBufferPartialReads();
    std::cout << "test_ndjson: ALL PASSED\n";
    return 0;
}
