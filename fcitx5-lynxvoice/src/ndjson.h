#pragma once

#include <cstdint>
#include <cstdlib>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace lynxvoice {

enum class VoiceEventType {
    Unknown,
    State,
    Partial,
    Final,
    Error,
    AudioLevel,
    Status,
};

struct FinalMetrics {
    std::optional<double> coldStartMs;
    std::optional<double> ttfpMs;
    std::optional<double> endToFinalMs;
    std::optional<double> audioDurMs;
};

struct VoiceEvent {
    VoiceEventType type = VoiceEventType::Unknown;
    std::string sessionId;
    std::string state;
    std::string engine;
    uint32_t pass = 0;
    std::string text;
    std::string code;
    std::string message;
    std::string fallback;
    double rms = 0.0;
    bool vad = false;
    uint64_t tsUs = 0;
    FinalMetrics metrics;
};

inline std::string jsonEscape(std::string_view input) {
    std::string out;
    out.reserve(input.size() + 2);
    for (unsigned char c : input) {
        switch (c) {
        case '"':
            out += "\\\"";
            break;
        case '\\':
            out += "\\\\";
            break;
        case '\b':
            out += "\\b";
            break;
        case '\f':
            out += "\\f";
            break;
        case '\n':
            out += "\\n";
            break;
        case '\r':
            out += "\\r";
            break;
        case '\t':
            out += "\\t";
            break;
        default:
            if (c < 0x20) {
                static constexpr char kHex[] = "0123456789abcdef";
                out += "\\u00";
                out += kHex[(c >> 4) & 0x0f];
                out += kHex[c & 0x0f];
            } else {
                out += static_cast<char>(c);
            }
            break;
        }
    }
    return out;
}

inline std::string encodeStartCommand(std::string_view mode,
                                      std::string_view engine) {
    std::string out = "{\"cmd\":\"start\",\"mode\":\"";
    out += jsonEscape(mode);
    out += "\",\"engine\":\"";
    out += jsonEscape(engine);
    out += "\"}\n";
    return out;
}

inline std::string encodeStopCommand() { return "{\"cmd\":\"stop\"}\n"; }
inline std::string encodeCancelCommand() { return "{\"cmd\":\"cancel\"}\n"; }
inline std::string encodeStatusCommand() { return "{\"cmd\":\"status\"}\n"; }

class LineBuffer {
public:
    static constexpr size_t kMaxLineBytes = 256 * 1024;

    void append(std::string_view chunk) { buf_.append(chunk); }

    bool popLine(std::string &out) {
        const size_t pos = buf_.find('\n');
        if (pos == std::string::npos) {
            if (buf_.size() > kMaxLineBytes) {
                // Drop runaway unterminated garbage line.
                buf_.clear();
                overflowed_ = true;
            }
            return false;
        }
        if (overflowed_) {
            buf_.erase(0, pos + 1);
            overflowed_ = false;
            return false;
        }
        if (pos > kMaxLineBytes) {
            buf_.erase(0, pos + 1);
            return false;
        }
        size_t len = pos;
        if (len > 0 && buf_[len - 1] == '\r') {
            --len;
        }
        out.assign(buf_, 0, len);
        buf_.erase(0, pos + 1);
        return true;
    }

    void clear() {
        buf_.clear();
        overflowed_ = false;
    }

    size_t pending() const { return buf_.size(); }

private:
    std::string buf_;
    bool overflowed_ = false;
};

namespace detail {

inline void appendUtf8(std::string &out, uint32_t cp) {
    if (cp <= 0x7f) {
        out.push_back(static_cast<char>(cp));
    } else if (cp <= 0x7ff) {
        out.push_back(static_cast<char>(0xc0 | (cp >> 6)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3f)));
    } else if (cp <= 0xffff) {
        out.push_back(static_cast<char>(0xe0 | (cp >> 12)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3f)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3f)));
    } else if (cp <= 0x10ffff) {
        out.push_back(static_cast<char>(0xf0 | (cp >> 18)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 12) & 0x3f)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3f)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3f)));
    }
}

class JsonCursor {
public:
    static constexpr int kMaxDepth = 16;

    explicit JsonCursor(std::string_view src) : s_(src) {}

    void skipWs() {
        while (pos_ < s_.size()) {
            char c = s_[pos_];
            if (c == ' ' || c == '\t' || c == '\r' || c == '\n') {
                ++pos_;
            } else {
                break;
            }
        }
    }

    bool eof() const { return pos_ >= s_.size(); }
    char peek() const { return pos_ < s_.size() ? s_[pos_] : '\0'; }

    bool consume(char expected) {
        skipWs();
        if (pos_ < s_.size() && s_[pos_] == expected) {
            ++pos_;
            return true;
        }
        return false;
    }

    bool parseHex4(uint32_t &value) {
        if (pos_ + 4 > s_.size()) {
            return false;
        }
        value = 0;
        for (int i = 0; i < 4; ++i) {
            char c = s_[pos_++];
            value <<= 4;
            if (c >= '0' && c <= '9') {
                value |= static_cast<uint32_t>(c - '0');
            } else if (c >= 'a' && c <= 'f') {
                value |= static_cast<uint32_t>(c - 'a' + 10);
            } else if (c >= 'A' && c <= 'F') {
                value |= static_cast<uint32_t>(c - 'A' + 10);
            } else {
                return false;
            }
        }
        return true;
    }

    bool parseString(std::string &out) {
        skipWs();
        if (!consume('"')) {
            return false;
        }
        out.clear();
        while (pos_ < s_.size()) {
            unsigned char c = static_cast<unsigned char>(s_[pos_++]);
            if (c == '"') {
                return true;
            }
            if (c < 0x20) {
                return false;
            }
            if (c != '\\') {
                out.push_back(static_cast<char>(c));
                continue;
            }
            if (pos_ >= s_.size()) {
                return false;
            }
            char esc = s_[pos_++];
            switch (esc) {
            case '"':
                out.push_back('"');
                break;
            case '\\':
                out.push_back('\\');
                break;
            case '/':
                out.push_back('/');
                break;
            case 'b':
                out.push_back('\b');
                break;
            case 'f':
                out.push_back('\f');
                break;
            case 'n':
                out.push_back('\n');
                break;
            case 'r':
                out.push_back('\r');
                break;
            case 't':
                out.push_back('\t');
                break;
            case 'u': {
                uint32_t code = 0;
                if (!parseHex4(code)) {
                    return false;
                }
                if (code >= 0xd800 && code <= 0xdbff) {
                    if (pos_ + 2 > s_.size() || s_[pos_] != '\\' ||
                        s_[pos_ + 1] != 'u') {
                        return false;
                    }
                    pos_ += 2;
                    uint32_t low = 0;
                    if (!parseHex4(low) || low < 0xdc00 || low > 0xdfff) {
                        return false;
                    }
                    code = 0x10000 + (((code - 0xd800) << 10) | (low - 0xdc00));
                } else if (code >= 0xdc00 && code <= 0xdfff) {
                    return false;
                }
                appendUtf8(out, code);
                break;
            }
            default:
                return false;
            }
        }
        return false;
    }

    bool parseNumber(double &out) {
        skipWs();
        const size_t start = pos_;
        if (pos_ < s_.size() && s_[pos_] == '-') {
            ++pos_;
        }
        if (pos_ >= s_.size()) {
            return false;
        }
        if (s_[pos_] == '0') {
            ++pos_;
        } else if (s_[pos_] >= '1' && s_[pos_] <= '9') {
            while (pos_ < s_.size() && s_[pos_] >= '0' && s_[pos_] <= '9') {
                ++pos_;
            }
        } else {
            return false;
        }
        if (pos_ < s_.size() && s_[pos_] == '.') {
            ++pos_;
            if (pos_ >= s_.size() || s_[pos_] < '0' || s_[pos_] > '9') {
                return false;
            }
            while (pos_ < s_.size() && s_[pos_] >= '0' && s_[pos_] <= '9') {
                ++pos_;
            }
        }
        if (pos_ < s_.size() && (s_[pos_] == 'e' || s_[pos_] == 'E')) {
            ++pos_;
            if (pos_ < s_.size() && (s_[pos_] == '+' || s_[pos_] == '-')) {
                ++pos_;
            }
            if (pos_ >= s_.size() || s_[pos_] < '0' || s_[pos_] > '9') {
                return false;
            }
            while (pos_ < s_.size() && s_[pos_] >= '0' && s_[pos_] <= '9') {
                ++pos_;
            }
        }
        std::string tmp(s_.substr(start, pos_ - start));
        char *end = nullptr;
        out = std::strtod(tmp.c_str(), &end);
        return end == tmp.c_str() + tmp.size();
    }

    bool parseLiteral(std::string_view lit) {
        skipWs();
        if (s_.substr(pos_, lit.size()) == lit) {
            pos_ += lit.size();
            return true;
        }
        return false;
    }

    bool skipValue(int depth) {
        if (depth > kMaxDepth) {
            return false;
        }
        skipWs();
        if (eof()) {
            return false;
        }
        char c = peek();
        if (c == '"') {
            std::string tmp;
            return parseString(tmp);
        }
        if (c == '{') {
            ++pos_;
            skipWs();
            if (consume('}')) {
                return true;
            }
            for (;;) {
                std::string key;
                if (!parseString(key) || !consume(':') ||
                    !skipValue(depth + 1)) {
                    return false;
                }
                if (consume('}')) {
                    return true;
                }
                if (!consume(',')) {
                    return false;
                }
            }
        }
        if (c == '[') {
            ++pos_;
            skipWs();
            if (consume(']')) {
                return true;
            }
            for (;;) {
                if (!skipValue(depth + 1)) {
                    return false;
                }
                if (consume(']')) {
                    return true;
                }
                if (!consume(',')) {
                    return false;
                }
            }
        }
        if (c == 't') {
            return parseLiteral("true");
        }
        if (c == 'f') {
            return parseLiteral("false");
        }
        if (c == 'n') {
            return parseLiteral("null");
        }
        double num = 0.0;
        return parseNumber(num);
    }

    bool parseMetricsObject(FinalMetrics &m) {
        if (!consume('{')) {
            return false;
        }
        skipWs();
        if (consume('}')) {
            return true;
        }
        for (;;) {
            std::string key;
            if (!parseString(key) || !consume(':')) {
                return false;
            }
            double val = 0.0;
            if (key == "cold_start_ms" || key == "ttfp_ms" ||
                key == "end_to_final_ms" || key == "audio_dur_ms") {
                if (!parseNumber(val)) {
                    return false;
                }
                if (key == "cold_start_ms") {
                    m.coldStartMs = val;
                } else if (key == "ttfp_ms") {
                    m.ttfpMs = val;
                } else if (key == "end_to_final_ms") {
                    m.endToFinalMs = val;
                } else if (key == "audio_dur_ms") {
                    m.audioDurMs = val;
                }
            } else if (!skipValue(1)) {
                return false;
            }
            if (consume('}')) {
                return true;
            }
            if (!consume(',')) {
                return false;
            }
        }
    }

private:
    std::string_view s_;
    size_t pos_ = 0;
};

} // namespace detail

inline bool parseVoiceEvent(std::string_view line, VoiceEvent &ev) {
    ev = VoiceEvent{};
    detail::JsonCursor cur(line);
    if (!cur.consume('{')) {
        return false;
    }
    cur.skipWs();
    if (cur.consume('}')) {
        return false;
    }

    std::string evName;
    for (;;) {
        std::string key;
        if (!cur.parseString(key) || !cur.consume(':')) {
            return false;
        }
        cur.skipWs();
        if (cur.peek() == 'n' && cur.parseLiteral("null")) {
            // Optional nullable fields simply stay at their default.
        } else if (key == "ev") {
            if (!cur.parseString(evName)) {
                return false;
            }
        } else if (key == "session_id" || key == "active_session_id") {
            if (!cur.parseString(ev.sessionId)) {
                return false;
            }
        } else if (key == "state") {
            if (!cur.parseString(ev.state)) {
                return false;
            }
        } else if (key == "engine") {
            if (!cur.parseString(ev.engine)) {
                return false;
            }
        } else if (key == "text") {
            if (!cur.parseString(ev.text)) {
                return false;
            }
        } else if (key == "code") {
            if (!cur.parseString(ev.code)) {
                return false;
            }
        } else if (key == "message") {
            if (!cur.parseString(ev.message)) {
                return false;
            }
        } else if (key == "fallback") {
            if (!cur.parseString(ev.fallback)) {
                return false;
            }
        } else if (key == "pass") {
            double num = 0.0;
            if (!cur.parseNumber(num) || num < 0.0) {
                return false;
            }
            ev.pass = static_cast<uint32_t>(num);
        } else if (key == "rms") {
            if (!cur.parseNumber(ev.rms)) {
                return false;
            }
        } else if (key == "ts_us") {
            double num = 0.0;
            if (!cur.parseNumber(num) || num < 0.0) {
                return false;
            }
            ev.tsUs = static_cast<uint64_t>(num);
        } else if (key == "vad") {
            if (cur.parseLiteral("true")) {
                ev.vad = true;
            } else if (cur.parseLiteral("false")) {
                ev.vad = false;
            } else {
                return false;
            }
        } else if (key == "metrics") {
            if (!cur.parseMetricsObject(ev.metrics)) {
                return false;
            }
        } else if (!cur.skipValue(1)) {
            return false;
        }

        if (cur.consume('}')) {
            break;
        }
        if (!cur.consume(',')) {
            return false;
        }
    }

    cur.skipWs();
    if (!cur.eof() || evName.empty()) {
        return false;
    }

    if (evName == "state") {
        ev.type = VoiceEventType::State;
    } else if (evName == "partial") {
        ev.type = VoiceEventType::Partial;
    } else if (evName == "final") {
        ev.type = VoiceEventType::Final;
    } else if (evName == "error") {
        ev.type = VoiceEventType::Error;
    } else if (evName == "audio_level") {
        ev.type = VoiceEventType::AudioLevel;
    } else if (evName == "status") {
        ev.type = VoiceEventType::Status;
    } else {
        ev.type = VoiceEventType::Unknown;
    }
    return true;
}

} // namespace lynxvoice
