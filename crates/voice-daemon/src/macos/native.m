// macOS platform bridge for LynxVoice: microphone access, CoreAudio capture,
// global hotkey event tap, and synthetic Unicode text insertion.
//
// Kept in Objective-C so the daemon does not need to pull in an Objective-C
// runtime crate just for TCC prompts and AVFoundation status queries.

#import <AVFoundation/AVFoundation.h>
#import <ApplicationServices/ApplicationServices.h>
#import <AudioToolbox/AudioToolbox.h>
#import <CoreAudio/CoreAudio.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>

#include <notify.h>

#include <errno.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define LV_AUDIO_CAPACITY 64000
#define LV_MAX_FRAMES 8192

typedef struct {
    AudioUnit unit;
    pthread_mutex_t mutex;
    pthread_cond_t cond;
    int16_t *ring;
    size_t capacity;
    size_t read_pos;
    size_t write_pos;
    size_t count;
    bool running;
    uint32_t sample_rate;
    int16_t scratch[LV_MAX_FRAMES];
} LvMacAudio;

int lynx_macos_microphone_status(void) {
    AVAuthorizationStatus status =
        [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
    switch (status) {
    case AVAuthorizationStatusAuthorized:
        return 1;
    case AVAuthorizationStatusDenied:
    case AVAuthorizationStatusRestricted:
        return 0;
    case AVAuthorizationStatusNotDetermined:
    default:
        return -1;
    }
}

int lynx_macos_microphone_request(void) {
    int status = lynx_macos_microphone_status();
    if (status >= 0) {
        return status;
    }
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    __block int result = 0;
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio
                             completionHandler:^(BOOL granted) {
                               result = granted ? 1 : 0;
                               dispatch_semaphore_signal(sem);
                             }];
    dispatch_time_t timeout =
        dispatch_time(DISPATCH_TIME_NOW, (int64_t)(60 * NSEC_PER_SEC));
    if (dispatch_semaphore_wait(sem, timeout) != 0) {
        return 0;
    }
    return result;
}

int lynx_macos_accessibility_trusted(int prompt) {
    if (prompt) {
        NSDictionary *options = @{
            (__bridge NSString *)kAXTrustedCheckOptionPrompt : @YES
        };
        return AXIsProcessTrustedWithOptions(
                   (__bridge CFDictionaryRef)options)
                   ? 1
                   : 0;
    }
    return AXIsProcessTrusted() ? 1 : 0;
}

// Blocks until TCC reports an Accessibility authorization change. macOS caches
// AXIsProcessTrusted for the process lifetime, so a daemon started before the
// grant has to restart itself after the notification arrives.
void lynx_macos_wait_accessibility_change(void) {
    static NSString *const name =
        @"com.apple.TCC.kTCCServiceAccessibility.authorization.changed";
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    int token = 0;
    uint32_t status = notify_register_dispatch(
        name.UTF8String, &token,
        dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^(int t) {
          (void)t;
          dispatch_semaphore_signal(sem);
        });
    id observer = [[NSDistributedNotificationCenter defaultCenter]
        addObserverForName:name
                    object:nil
                     queue:[NSOperationQueue new]
                usingBlock:^(NSNotification *note) {
                  (void)note;
                  dispatch_semaphore_signal(sem);
                }];
    dispatch_semaphore_wait(sem, DISPATCH_TIME_FOREVER);
    if (status == NOTIFY_STATUS_OK) {
        notify_cancel(token);
    }
    [[NSDistributedNotificationCenter defaultCenter] removeObserver:observer];
}

static bool lv_ax_bool_attribute(AXUIElementRef element, CFStringRef attribute,
                                 bool *value) {
    CFTypeRef raw = NULL;
    AXError err = AXUIElementCopyAttributeValue(element, attribute, &raw);
    if (err != kAXErrorSuccess || !raw) {
        return false;
    }
    bool ok = CFGetTypeID(raw) == CFBooleanGetTypeID();
    if (ok) {
        *value = CFBooleanGetValue((CFBooleanRef)raw) ? true : false;
    }
    CFRelease(raw);
    return ok;
}

static bool lv_ax_settable(AXUIElementRef element, CFStringRef attribute,
                           bool *saw_result) {
    Boolean settable = false;
    AXError err = AXUIElementIsAttributeSettable(element, attribute, &settable);
    if (err != kAXErrorSuccess) {
        return false;
    }
    *saw_result = true;
    return settable ? true : false;
}

static bool lv_text_role(AXUIElementRef element) {
    CFTypeRef raw_role = NULL;
    AXError err =
        AXUIElementCopyAttributeValue(element, kAXRoleAttribute, &raw_role);
    if (err != kAXErrorSuccess || !raw_role) {
        return true;
    }
    bool result = false;
    if (CFGetTypeID(raw_role) == CFStringGetTypeID()) {
        CFStringRef role = (CFStringRef)raw_role;
        if (CFEqual(role, kAXTextFieldRole) || CFEqual(role, kAXTextAreaRole) ||
            CFEqual(role, kAXComboBoxRole)) {
            bool saw_sellable = false;
            bool settable =
                lv_ax_settable(element, kAXValueAttribute, &saw_sellable);
            settable |= lv_ax_settable(element, kAXSelectedTextRangeAttribute,
                                       &saw_sellable);
            settable |= lv_ax_settable(element, kAXSelectedTextAttribute,
                                       &saw_sellable);
            result = settable || !saw_sellable;
        } else if (CFEqual(role, kAXGroupRole)) {
            bool saw_sellable = false;
            bool settable =
                lv_ax_settable(element, kAXValueAttribute, &saw_sellable);
            settable |= lv_ax_settable(element, kAXSelectedTextRangeAttribute,
                                       &saw_sellable);
            settable |= lv_ax_settable(element, kAXSelectedTextAttribute,
                                       &saw_sellable);
            result = settable;
        }
    } else {
        result = true;
    }
    CFRelease(raw_role);
    return result;
}

// 1 = editable (or accessibility focus unavailable), 0 = definitely not editable.
int lynx_macos_focused_element_editable(int32_t pid) {
    if (!AXIsProcessTrusted()) {
        return 0;
    }
    if (pid <= 0) {
        return 1;
    }
    AXUIElementRef app = AXUIElementCreateApplication((pid_t)pid);
    if (!app) {
        return 1;
    }
    AXUIElementSetMessagingTimeout(app, 0.15f);
    CFTypeRef focused = NULL;
    AXError err = AXUIElementCopyAttributeValue(
        app, kAXFocusedUIElementAttribute, &focused);
    if (err != kAXErrorSuccess || !focused) {
        AXUIElementSetAttributeValue(app, CFSTR("AXManualAccessibility"),
                                     kCFBooleanTrue);
        CFRelease(app);
        return 1;
    }
    AXUIElementRef element = (AXUIElementRef)focused;
    AXUIElementSetMessagingTimeout(element, 0.1f);
    bool enabled = true;
    bool result = true;
    if (lv_ax_bool_attribute(element, kAXEnabledAttribute, &enabled) &&
        !enabled) {
        result = false;
    } else {
        result = lv_text_role(element);
    }
    CFRelease(element);
    CFRelease(app);
    return result ? 1 : 0;
}

void lynx_macos_wake_app(int32_t pid) {
    if (!AXIsProcessTrusted()) {
        return;
    }
    if (pid <= 0 || pid == getpid()) {
        return;
    }
    static pid_t last_pid = 0;
    if ((pid_t)pid == last_pid) {
        return;
    }
    last_pid = (pid_t)pid;
    AXUIElementRef app = AXUIElementCreateApplication((pid_t)pid);
    if (!app) {
        return;
    }
    AXUIElementSetMessagingTimeout(app, 0.05f);
    AXUIElementSetAttributeValue(app, CFSTR("AXManualAccessibility"),
                                 kCFBooleanTrue);
    AXUIElementSetAttributeValue(app, CFSTR("AXEnhancedUserInterface"),
                                 kCFBooleanTrue);
    CFRelease(app);
}

static OSStatus lv_audio_callback(void *refcon,
                                  AudioUnitRenderActionFlags *ioActionFlags,
                                  const AudioTimeStamp *inTimeStamp,
                                  UInt32 inBusNumber, UInt32 inNumberFrames,
                                  AudioBufferList *ioData) {
    (void)ioData;
    LvMacAudio *ctx = (LvMacAudio *)refcon;
    if (!ctx || !ctx->running || inNumberFrames == 0) {
        return noErr;
    }
    UInt32 frames = inNumberFrames;
    if (frames > LV_MAX_FRAMES) {
        frames = LV_MAX_FRAMES;
    }
    AudioBufferList bufferList;
    memset(&bufferList, 0, sizeof(bufferList));
    bufferList.mNumberBuffers = 1;
    bufferList.mBuffers[0].mNumberChannels = 1;
    bufferList.mBuffers[0].mDataByteSize = frames * sizeof(int16_t);
    bufferList.mBuffers[0].mData = ctx->scratch;

    OSStatus status = AudioUnitRender(ctx->unit, ioActionFlags, inTimeStamp,
                                      inBusNumber, frames, &bufferList);
    if (status != noErr) {
        return status;
    }
    size_t n = bufferList.mBuffers[0].mDataByteSize / sizeof(int16_t);
    if (n > frames) {
        n = frames;
    }
    if (n == 0) {
        return noErr;
    }
    pthread_mutex_lock(&ctx->mutex);
    for (size_t i = 0; i < n; ++i) {
        if (ctx->count == ctx->capacity) {
            ctx->read_pos = (ctx->read_pos + 1) % ctx->capacity;
            ctx->count--;
        }
        ctx->ring[ctx->write_pos] = ctx->scratch[i];
        ctx->write_pos = (ctx->write_pos + 1) % ctx->capacity;
        ctx->count++;
    }
    pthread_cond_signal(&ctx->cond);
    pthread_mutex_unlock(&ctx->mutex);
    return noErr;
}

void *lynx_macos_audio_new(void) {
    LvMacAudio *ctx = calloc(1, sizeof(*ctx));
    if (!ctx) {
        return NULL;
    }
    ctx->ring = malloc(LV_AUDIO_CAPACITY * sizeof(int16_t));
    if (!ctx->ring) {
        free(ctx);
        return NULL;
    }
    ctx->capacity = LV_AUDIO_CAPACITY;
    pthread_mutex_init(&ctx->mutex, NULL);
    pthread_cond_init(&ctx->cond, NULL);
    return ctx;
}

int lynx_macos_audio_start(void *handle) {
    LvMacAudio *ctx = (LvMacAudio *)handle;
    if (!ctx) {
        return -1;
    }
    if (lynx_macos_microphone_request() != 1) {
        return -2;
    }

    AudioComponentDescription desc;
    memset(&desc, 0, sizeof(desc));
    desc.componentType = kAudioUnitType_Output;
    desc.componentSubType = kAudioUnitSubType_HALOutput;
    desc.componentManufacturer = kAudioUnitManufacturer_Apple;
    AudioComponent component = AudioComponentFindNext(NULL, &desc);
    if (!component) {
        return -3;
    }
    AudioUnit unit = NULL;
    OSStatus status = AudioComponentInstanceNew(component, &unit);
    if (status != noErr || !unit) {
        return -4;
    }
    ctx->unit = unit;

    UInt32 enable = 1;
    UInt32 disable = 0;
    status = AudioUnitSetProperty(unit, kAudioOutputUnitProperty_EnableIO,
                                  kAudioUnitScope_Input, 1, &enable,
                                  sizeof(enable));
    if (status != noErr) {
        goto fail;
    }
    status = AudioUnitSetProperty(unit, kAudioOutputUnitProperty_EnableIO,
                                  kAudioUnitScope_Output, 0, &disable,
                                  sizeof(disable));
    if (status != noErr) {
        goto fail;
    }

    AudioDeviceID device = kAudioObjectUnknown;
    UInt32 device_size = sizeof(device);
    AudioObjectPropertyAddress address = {
        kAudioHardwarePropertyDefaultInputDevice,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    status = AudioObjectGetPropertyData(kAudioObjectSystemObject, &address, 0,
                                        NULL, &device_size, &device);
    if (status != noErr || device == kAudioObjectUnknown || device == 0) {
        goto fail;
    }
    status = AudioUnitSetProperty(unit, kAudioOutputUnitProperty_CurrentDevice,
                                  kAudioUnitScope_Global, 0, &device,
                                  sizeof(device));
    if (status != noErr) {
        goto fail;
    }

    Float64 device_rate = 48000.0;
    UInt32 rate_size = sizeof(device_rate);
    AudioObjectPropertyAddress rate_address = {
        kAudioDevicePropertyNominalSampleRate,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    if (AudioObjectGetPropertyData(device, &rate_address, 0, NULL, &rate_size,
                                   &device_rate) != noErr ||
        device_rate < 8000.0 || device_rate > 192000.0) {
        device_rate = 48000.0;
    }
    ctx->sample_rate = (uint32_t)(device_rate + 0.5);

    // TN2091: keep the client format at the hardware sample rate; resample in
    // the caller so captured audio never runs faster/slower than wall time.
    AudioStreamBasicDescription format;
    memset(&format, 0, sizeof(format));
    format.mSampleRate = device_rate;
    format.mFormatID = kAudioFormatLinearPCM;
    format.mFormatFlags =
        kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked;
    format.mBitsPerChannel = 16;
    format.mChannelsPerFrame = 1;
    format.mFramesPerPacket = 1;
    format.mBytesPerFrame = 2;
    format.mBytesPerPacket = 2;
    status = AudioUnitSetProperty(unit, kAudioUnitProperty_StreamFormat,
                                  kAudioUnitScope_Output, 1, &format,
                                  sizeof(format));
    if (status != noErr) {
        goto fail;
    }

    AURenderCallbackStruct callback = {lv_audio_callback, ctx};
    status = AudioUnitSetProperty(
        unit, kAudioOutputUnitProperty_SetInputCallback,
        kAudioUnitScope_Global, 0, &callback, sizeof(callback));
    if (status != noErr) {
        goto fail;
    }

    ctx->running = true;
    status = AudioUnitInitialize(unit);
    if (status != noErr) {
        goto fail;
    }
    status = AudioOutputUnitStart(unit);
    if (status != noErr) {
        AudioUnitUninitialize(unit);
        goto fail;
    }
    return 0;

fail:
    ctx->running = false;
    if (ctx->unit) {
        AudioComponentInstanceDispose(ctx->unit);
        ctx->unit = NULL;
    }
    return status != noErr ? status : -5;
}

int lynx_macos_audio_sample_rate(void *handle) {
    LvMacAudio *ctx = (LvMacAudio *)handle;
    return ctx && ctx->sample_rate ? (int)ctx->sample_rate : 0;
}

long lynx_macos_audio_read(void *handle, int16_t *out, size_t max_samples,
                           int timeout_ms) {
    LvMacAudio *ctx = (LvMacAudio *)handle;
    if (!ctx || !out || max_samples == 0) {
        return -1;
    }
    struct timespec deadline;
    clock_gettime(CLOCK_REALTIME, &deadline);
    int64_t nsec = deadline.tv_nsec;
    if (timeout_ms > 0) {
        nsec += (int64_t)timeout_ms * 1000000LL;
    }
    deadline.tv_sec += nsec / 1000000000LL;
    deadline.tv_nsec = nsec % 1000000000LL;

    pthread_mutex_lock(&ctx->mutex);
    while (ctx->count == 0 && ctx->running) {
        int rc = pthread_cond_timedwait(&ctx->cond, &ctx->mutex, &deadline);
        if (rc == ETIMEDOUT) {
            pthread_mutex_unlock(&ctx->mutex);
            return -2;
        }
    }
    if (ctx->count == 0) {
        bool still_running = ctx->running;
        pthread_mutex_unlock(&ctx->mutex);
        return still_running ? -2 : 0;
    }
    size_t n = ctx->count < max_samples ? ctx->count : max_samples;
    for (size_t i = 0; i < n; ++i) {
        out[i] = ctx->ring[ctx->read_pos];
        ctx->read_pos = (ctx->read_pos + 1) % ctx->capacity;
    }
    ctx->count -= n;
    pthread_mutex_unlock(&ctx->mutex);
    return (long)n;
}

void lynx_macos_audio_free(void *handle) {
    LvMacAudio *ctx = (LvMacAudio *)handle;
    if (!ctx) {
        return;
    }
    pthread_mutex_lock(&ctx->mutex);
    ctx->running = false;
    pthread_cond_broadcast(&ctx->cond);
    pthread_mutex_unlock(&ctx->mutex);
    if (ctx->unit) {
        AudioOutputUnitStop(ctx->unit);
        AudioUnitUninitialize(ctx->unit);
        AudioComponentInstanceDispose(ctx->unit);
        ctx->unit = NULL;
    }
    pthread_mutex_destroy(&ctx->mutex);
    pthread_cond_destroy(&ctx->cond);
    free(ctx->ring);
    free(ctx);
}

typedef int (*LynxMacKeyCallback)(void *ctx, int kind, uint16_t keycode,
                                  uint64_t flags, int autorepeat,
                                  int target_pid);

typedef struct {
    LynxMacKeyCallback callback;
    void *ctx;
    CFMachPortRef tap;
} LvHotkeyState;

static CGEventRef lv_hotkey_callback(CGEventTapProxy proxy, CGEventType type,
                                     CGEventRef event, void *refcon) {
    (void)proxy;
    LvHotkeyState *state = (LvHotkeyState *)refcon;
    if (!state) {
        return event;
    }
    if (type == kCGEventTapDisabledByTimeout ||
        type == kCGEventTapDisabledByUserInput) {
        if (state->tap) {
            CGEventTapEnable(state->tap, true);
        }
        return event;
    }
    int kind = -1;
    if (type == kCGEventKeyDown) {
        kind = 0;
    } else if (type == kCGEventKeyUp) {
        kind = 1;
    } else if (type == kCGEventFlagsChanged) {
        kind = 2;
    } else if (type == kCGEventLeftMouseDown || type == kCGEventRightMouseDown ||
               type == kCGEventOtherMouseDown) {
        kind = 3;
    }
    int consume = 0;
    if (kind >= 0 && state->callback) {
        int64_t code = kind <= 2
                           ? CGEventGetIntegerValueField(
                                 event, kCGKeyboardEventKeycode)
                           : 0;
        CGEventFlags flags = CGEventGetFlags(event);
        int64_t repeat = kind <= 2
                             ? CGEventGetIntegerValueField(
                                   event, kCGKeyboardEventAutorepeat)
                             : 0;
        int64_t target_pid = CGEventGetIntegerValueField(
            event, kCGEventTargetUnixProcessID);
        consume = state->callback(state->ctx, kind, (uint16_t)code,
                                  (uint64_t)flags, repeat ? 1 : 0,
                                  (int)target_pid);
    }
    return consume ? NULL : event;
}

// Blocks on the current thread's run loop while the event tap is active.
// Returns 0 if the tap was torn down, -1 when accessibility is not granted.
int lynx_macos_hotkey_run_once(LynxMacKeyCallback callback, void *ctx) {
    if (!AXIsProcessTrusted()) {
        return -1;
    }
    CGEventMask mask = CGEventMaskBit(kCGEventKeyDown) |
                       CGEventMaskBit(kCGEventKeyUp) |
                       CGEventMaskBit(kCGEventFlagsChanged) |
                       CGEventMaskBit(kCGEventLeftMouseDown) |
                       CGEventMaskBit(kCGEventRightMouseDown) |
                       CGEventMaskBit(kCGEventOtherMouseDown);
    LvHotkeyState state = {callback, ctx, NULL};
    CFMachPortRef tap = CGEventTapCreate(
        kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionDefault,
        mask, lv_hotkey_callback, &state);
    if (!tap) {
        return -1;
    }
    state.tap = tap;
    CFRunLoopSourceRef source =
        CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0);
    if (!source) {
        CFRelease(tap);
        return -1;
    }
    CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
    CGEventTapEnable(tap, true);
    CFRunLoopRun();
    CFRunLoopRemoveSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
    CFRelease(source);
    CFRelease(tap);
    return 0;
}

int lynx_macos_post_text(const char *utf8) {
    if (!utf8 || !*utf8) {
        return 0;
    }
    if (!AXIsProcessTrusted()) {
        return -1;
    }
    CFStringRef string = CFStringCreateWithCString(
        kCFAllocatorDefault, utf8, kCFStringEncodingUTF8);
    if (!string) {
        return -2;
    }
    CFIndex length = CFStringGetLength(string);
    if (length <= 0) {
        CFRelease(string);
        return 0;
    }
    UniChar *buffer = malloc((size_t)length * sizeof(UniChar));
    if (!buffer) {
        CFRelease(string);
        return -3;
    }
    CFStringGetCharacters(string, CFRangeMake(0, length), buffer);
    CFRelease(string);

    CGEventSourceRef source =
        CGEventSourceCreate(kCGEventSourceStateCombinedSessionState);
    if (!source) {
        free(buffer);
        return -4;
    }

    CFIndex offset = 0;
    while (offset < length) {
        CFIndex chunk = length - offset;
        if (chunk > 20) {
            chunk = 20;
        }
        if (offset + chunk < length && buffer[offset + chunk - 1] >= 0xD800 &&
            buffer[offset + chunk - 1] <= 0xDBFF && chunk > 1) {
            chunk -= 1;
        }
        CGEventRef down = CGEventCreateKeyboardEvent(source, 0, true);
        CGEventRef up = CGEventCreateKeyboardEvent(source, 0, false);
        if (!down || !up) {
            if (down) {
                CFRelease(down);
            }
            if (up) {
                CFRelease(up);
            }
            CFRelease(source);
            free(buffer);
            return -5;
        }
        CGEventKeyboardSetUnicodeString(down, (UniCharCount)chunk,
                                        buffer + offset);
        CGEventKeyboardSetUnicodeString(up, (UniCharCount)chunk,
                                        buffer + offset);
        CGEventSetFlags(down, 0);
        CGEventSetFlags(up, 0);
        CGEventPost(kCGHIDEventTap, down);
        CGEventPost(kCGHIDEventTap, up);
        CFRelease(down);
        CFRelease(up);
        offset += chunk;
        if (offset < length) {
            usleep(1000);
        }
    }
    CFRelease(source);
    free(buffer);
    return 0;
}
