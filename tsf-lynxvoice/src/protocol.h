#pragma once
// One local connection per utterance. Each message is one UTF-16 opcode
// followed by 0..8192 code units, with no terminator. Acks are HRESULTs.
#define LV_PIPE_PATH L"\\\\.\\pipe\\LynxVoice.TSF.v1.%lu.%lu"
#define LV_LIMIT 8192
#define LV_BEGIN L'B'
#define LV_UPDATE L'U'
#define LV_COMMIT L'F'
#define LV_CANCEL L'C'

// The broker advertises the configured key on a message-only window. Only
// the originating TSF thread can authorize LV_BEGIN on its local pipe.
#define LV_BROKER_NAME L"LynxVoice.Broker.12ae3692"
#define LV_KEY_PROP L"LynxVoice.Trigger"
#define LV_PRESS (WM_APP + 1)
#define LV_RELEASE (WM_APP + 2)
#define LV_ABORT (WM_APP + 3)
