# Building the Clipwright .deb on your own machine

A .deb built on one Ubuntu/Debian release links to that release's FFmpeg
libraries, so it installs only on matching releases. Build the package on the
machine where you will install it. The script reads the exact library
dependencies from the binary it builds.

```sh
sudo apt install build-essential pkg-config dpkg-dev git \
  libavformat-dev libavcodec-dev libavutil-dev libswscale-dev libavfilter-dev \
  libasound2-dev ffmpeg libxkbcommon-x11-0 libgl1 libegl1
curl https://sh.rustup.rs -sSf | sh -s -- -y && . "$HOME/.cargo/env"

git clone https://github.com/kdev636/IMovie
cd IMovie && git checkout claude/cool-brown-ukso0c
packaging/build-deb.sh
sudo apt install ./dist/clipwright_0.2.0-1_amd64.deb
```

If `build-deb.sh` fails with a missing `libav*` package, the FFmpeg development
package for your release has a different name. Install the version your release
provides, then rerun the script.
