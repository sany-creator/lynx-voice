"""Run through run-in-isolated-wayland.sh only. Requires dbus-python."""

import json
import os
from pathlib import Path
import subprocess as sp
import time
import wave

import dbus


runtime = Path(os.environ["XDG_RUNTIME_DIR"])
if not (runtime.name.startswith("lwl.") and os.environ.get("LYNX_NIRI_CFG") == str(runtime / "niri.kdl")
        and Path(os.environ["NIRI_SOCKET"]).parent == runtime and os.environ.get("LYNX_OUTER_SOCK")):
    raise SystemExit("Requires scripts/run-in-isolated-wayland.sh")

release = Path(__file__).resolve().parents[1] / "target/release"
binary = release / "lynx-voice"
sock = runtime / "settings-test.sock"
base = [binary, "--socket", sock]
audio = runtime / "mock.wav"
with wave.open(str(audio), "wb") as wav:
    wav.setparams((1, 2, 16000, 0, "NONE", ""))
    wav.writeframes(b"\x00\x12\x00\xee" * 96000)

bus = dbus.SessionBus()
name = "org.gnome.Mutter.RemoteDesktop"
remote = bus.get_object(name, "/org/gnome/Mutter/RemoteDesktop")
path = remote.CreateSession(dbus_interface=name)
pointer = dbus.Interface(bus.get_object(name, path), name + ".Session")


def move(dx, dy):
    pointer.NotifyPointerMotionRelative(float(dx), float(dy))
    time.sleep(0.07)


def settings_visible():
    return "LynxVoice" in sp.check_output(["niri", "msg", "windows"], text=True)


def wait_for(condition, label):
    for _ in range(80):
        if condition():
            return
        time.sleep(0.05)
    raise RuntimeError(label)


def test():
    daemon = sp.Popen([*base, "serve", "--engine", "mock", "--commit", "dry-run"])
    try:
        wait_for(sock.is_socket, "service did not start")
        try:
            pointer.Start()
            time.sleep(0.8)
            for cycle in range(3):
                replay = sp.Popen([*base, "ctl", "replay", str(audio), "--pace", "1"], stdout=sp.DEVNULL)
                try:
                    time.sleep(0.45)
                    assert daemon.poll() is None, daemon.returncode
                    layers = sp.check_output(["niri", "msg", "layers"], text=True)
                    assert "lynx-voice" in layers.split("Overlay layer:", 1)[1]
                    # Default 1280x720 Mutter output, nested niri with decorations.
                    move(-1800, -1400)
                    move(640, 640)
                    move(-16, 7)
                    move(16, 0)
                    time.sleep(1.25)
                    move(108, -33)
                    time.sleep(0.2)
                    pointer.NotifyPointerButton(272, True)
                    time.sleep(0.06)
                    pointer.NotifyPointerButton(272, False)
                    # Leave the pointer on the icon until unmap sends MouseLeave.
                    wait_for(settings_visible, "settings did not open")
                    status = json.loads(sp.check_output([*base, "ctl", "status"]))
                    assert status["state"] == "idle" and status["sessions_completed"] == 0
                    sp.run(["niri", "msg", "action", "close-window"], check=True)
                    wait_for(lambda: not settings_visible(), "settings did not close")
                    time.sleep(0.3)
                    assert daemon.poll() is None, daemon.returncode
                    print(f"PASS: settings cycle {cycle + 1}", flush=True)
                finally:
                    replay.terminate()
                    replay.wait(timeout=2)
            subprocess_result = sp.run([*base, "settings"])
            assert subprocess_result.returncode == 0
            wait_for(settings_visible, "settings did not open from CLI")
            sp.run(["niri", "msg", "action", "close-window"], check=True)
            wait_for(lambda: not settings_visible(), "settings did not close")
            print("PASS: settings command", flush=True)
            assert sp.run([*base, "stop"]).returncode == 0
            assert daemon.wait(timeout=3) == 0
        finally:
            if daemon.poll() is None:
                daemon.terminate()
                daemon.wait(timeout=2)
            pointer.Stop()
    finally:
        if daemon.poll() is None:
            daemon.terminate()
            daemon.wait(timeout=2)


test()
