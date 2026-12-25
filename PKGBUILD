# Maintainer: Abimanyu <https://github.com/abimanyug>

pkgname=layerone
pkgver=1.0.0
pkgrel=1
pkgdesc="Native Linux desktop cockpit for Klipper & Moonraker 3D printers with Happy Hare MMU support"
arch=('x86_64' 'aarch64')
url="https://github.com/abimanyug/LayerOne"
license=('GPL-3.0-only')
depends=(
    'dbus'
    'fontconfig'
    'freetype2'
    'gcc-libs'
    'glibc'
    'hicolor-icon-theme'
    'libxkbcommon'
    'openssl'
    'wayland'
)
makedepends=(
    'cargo'
    'pkgconf'
)
optdepends=(
    'xdg-desktop-portal: native desktop file picker for uploads and downloads'
    'libgl: hardware-accelerated rendering'
)
options=('!lto')
source=("${pkgname}-${pkgver}.tar.gz::${url}/archive/refs/tags/v${pkgver}.tar.gz")
# Run `updpkgsums` after publishing the v${pkgver} tag on GitHub Releases
sha256sums=('SKIP')

prepare() {
    cd "LayerOne-${pkgver}"
    export RUSTUP_TOOLCHAIN=stable
    cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}

build() {
    cd "LayerOne-${pkgver}"
    export RUSTUP_TOOLCHAIN=stable
    export CARGO_TARGET_DIR=target
    cargo build --frozen --release
}

check() {
    cd "LayerOne-${pkgver}"
    export RUSTUP_TOOLCHAIN=stable
    export CARGO_TARGET_DIR=target
    cargo test --frozen
}

package() {
    cd "LayerOne-${pkgver}"

    install -Dm0755 "target/release/layerone" \
        "$pkgdir/usr/bin/layerone"

    install -Dm0644 "assets/org.kde.layerone.desktop" \
        "$pkgdir/usr/share/applications/org.kde.layerone.desktop"

    install -Dm0644 "assets/org.kde.layerone.svg" \
        "$pkgdir/usr/share/icons/hicolor/scalable/apps/org.kde.layerone.svg"

    install -Dm0644 "assets/tray-icon.png" \
        "$pkgdir/usr/share/icons/hicolor/64x64/apps/org.kde.layerone.png"

    install -Dm0644 "README.md" \
        "$pkgdir/usr/share/doc/layerone/README.md"

    install -Dm0644 "LICENSE" \
        "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
}
