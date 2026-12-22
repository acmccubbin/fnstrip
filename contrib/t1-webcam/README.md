# The T1 camera in browsers, and on the camera button

The T1 camera only sends H.264, which browsers don't take from a camera. This decodes it into a
virtual webcam, "T1 camera (browser)", and gives fnstrip's camera button its live picture.

- **It follows your apps.** When one starts using the webcam, the real camera and its light come
  on, and the button shows the picture. The app sees a "Camera is starting" card for a moment.
  When the last one stops, the camera goes off.
- **A tap on the camera button during a call blocks the camera** for every app, which then see a
  "Camera is off" card. The next tap allows it again. The block stays after the call.
- **A tap outside a call** turns the camera on, to see yourself on the button, and off again.

`webcam on`, `webcam off` and `webcam toggle` do the same as the button.

One program (`t1-webcam-feed`) feeds the virtual webcam all session, because Chrome drops a
webcam whose feed stops, even for a moment.

## Install

It needs `ffmpeg`, Python 3 and v4l2loopback (on Arch: `v4l2loopback-dkms`). From this folder:

```sh
sudo cp v4l2loopback-modprobe.conf /etc/modprobe.d/v4l2loopback.conf
sudo cp v4l2loopback-modules-load.conf /etc/modules-load.d/v4l2loopback.conf
sudo modprobe v4l2loopback

install -Dm755 -t ~/.local/bin t1-webcam-feed webcam
install -Dm644 -t ~/.local/share/t1-webcam camera-off.png camera-starting.png
install -Dm644 -t ~/.config/systemd/user t1-webcam-feed.service t1-webcam.service
systemctl --user daemon-reload
systemctl --user enable --now t1-webcam-feed.service
```

Following your apps needs v4l2loopback 0.13 or later. With an older one, turn the camera on and
off by hand.

Then add the camera button to fnstrip's config:

```toml
[[extras]]
icon = "camera"
command = "webcam toggle"
status = "systemctl --user --quiet is-active t1-webcam.service"
```

**Had the version from before 0.6.0?** Close any app that's using the webcam, run `webcam off` and
the last five commands, then `systemctl --user restart t1-webcam-feed.service`.

## If something's wrong

- `journalctl --user -u t1-webcam-feed -u t1-webcam -n 30` says what happened.
- `fuser -v /dev/video10` lists who has the virtual webcam: the feed's `ffmpeg`, and any app
  using it.
- The picture stops after a sleep: tap the button off and on again.
