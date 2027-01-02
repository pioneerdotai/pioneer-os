# Fedora 44 bootc, linux/amd64
FROM quay.io/fedora/fedora-bootc@sha256:0c0b2ac26259ac2c9bb10106d87ed5ac27a53c043ea81a53fc008f5bcf1b27cf AS base

FROM base AS policy
RUN dnf -y --setopt=install_weak_deps=False install make selinux-policy-devel
WORKDIR /policy
COPY selinux/ ./
RUN make -f /usr/share/selinux/devel/Makefile pioneer.pp

FROM base AS utilities
RUN dnf -y --setopt=install_weak_deps=False install rust cargo gcc glibc-devel ca-certificates
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
RUN set -eu; \
    CARGO_HOME=/tmp/pioneer-cargo cargo build --locked --release --workspace; \
    cd target/release; \
    install -Dm0755 doctor /out/usr/bin/pioneer-os-doctor; \
    install -Dm0755 -t /out/usr/libexec/pioneer check grow-storage storage provision wait-listener init-postgres

FROM base
LABEL org.opencontainers.image.title="PioneerOS" \
      org.opencontainers.image.source="https://github.com/pioneerdotai/pioneer-os"

# Pre-create accounts before PGDG runs its inline sysusers recipes. Install
# the persistent definitions with rootfs after the RPM transaction.
RUN --mount=type=bind,source=rootfs/usr/lib/sysusers.d,target=/run/pioneer-users \
    systemd-sysusers /run/pioneer-users/pioneer.conf
RUN --mount=type=bind,source=.build,target=/run/assets \
    set -eux; \
    dnf -y --setopt=install_weak_deps=False install \
      NetworkManager wireless-regdb chrony openssh-server cloud-init cloud-utils-growpart \
      python3 python3-pyyaml shadow-utils sudo selinux-policy-targeted policycoreutils \
      e2fsprogs xfsprogs util-linux kmod procps-ng iproute busybox /run/assets/pg-*.rpm \
      git gh git-lfs git-delta lazygit tig diffutils patch cloc tokei \
      ripgrep fd-find tree file rsync findutils coreutils grep sed gawk \
      jq yq sqlite bc tar gzip bzip2 xz zstd zip unzip 7zip \
      curl wget2-wget openssh-clients bind-utils iputils openssl ca-certificates \
      python-unversioned-command python3-pip python-pip-wheel python3-pillow python3-devel uv \
      nodejs24-bin nodejs24-npm-bin pnpm \
      chromium-headless fontconfig \
      google-noto-sans-vf-fonts google-noto-serif-vf-fonts google-noto-sans-mono-vf-fonts \
      google-noto-color-emoji-fonts google-noto-sans-cjk-vf-fonts \
      liberation-sans-fonts liberation-serif-fonts liberation-mono-fonts \
      dejavu-sans-fonts dejavu-serif-fonts dejavu-sans-mono-fonts unifont-fonts \
      rsms-inter-fonts vercel-geist-vf-fonts vercel-geist-mono-vf-fonts \
      gcc gcc-c++ make glibc-devel binutils clang cmake ninja-build pkgconf-pkg-config \
      libsecret-devel rust cargo rustfmt clippy golang just \
      ffmpeg-free ImageMagick yt-dlp poppler-utils \
      libreoffice-core libreoffice-writer libreoffice-calc libreoffice-impress libreoffice-filters \
      btop htop lsof strace time hyperfine tmux; \
    dnf clean all; \
    if [ ! -e /usr/bin/psql ]; then ln -s /usr/pgsql-19/bin/psql /usr/bin/psql; fi; \
    test /usr/bin/psql -ef /usr/pgsql-19/bin/psql; \
    unzip -p /run/assets/bun.zip '*/bun' > /usr/bin/bun; \
    unzip -p /run/assets/fnm.zip fnm > /usr/bin/fnm; \
    chmod 0755 /usr/bin/bun /usr/bin/fnm; \
    ln -s bun /usr/bin/bunx; \
    install -Dm0644 /run/assets/bun.LICENSE /usr/share/licenses/bun/LICENSE.md; \
    install -Dm0644 /run/assets/fnm.LICENSE /usr/share/licenses/fnm/LICENSE; \
    install -d /usr/libexec/pioneer/msb; \
    install -m 0755 /run/assets/msb /run/assets/agentd /usr/libexec/pioneer/msb/; \
    install -m 0644 /run/assets/libkrunfw.so /usr/libexec/pioneer/msb/; \
    ln -s /usr/libexec/pioneer/msb/msb /usr/bin/msb; \
    install -m 0755 /run/assets/kividb/kividb /run/assets/livekit/livekit-server /usr/libexec/pioneer/; \
    install -D -m 0644 -t /usr/share/licenses/kividb /run/assets/kividb/LICENSE /run/assets/kividb/NOTICE /run/assets/kividb-source.tar.gz; \
    install -D -m 0644 -t /usr/share/licenses/livekit /run/assets/livekit/LICENSE; \
    command -v growpart; command -v sfdisk; command -v xfs_growfs

# Bundle the CLI and its native bindings without installing user-level Node
# shims, running package lifecycle scripts or downloading tools at first boot.
COPY tools/vite-plus/package*.json /usr/libexec/pioneer/vite-plus/
RUN set -eux; \
    cd /usr/libexec/pioneer/vite-plus; \
    npm ci --include=optional --ignore-scripts --no-audit --no-fund --cache=/run/vp-cache; \
    rm -rf /run/vp-cache; \
    ln -s "$PWD/node_modules/vite-plus/bin/vp" /usr/bin/vp

# Playwright's screenshot and PDF commands look up the shell by revision.
# Point that entry at Fedora's Chromium so both clients use the same RPM.
COPY tools/browser/package*.json /usr/libexec/pioneer/browser/
RUN set -eux; \
    cd /usr/libexec/pioneer/browser; \
    PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 npm ci --ignore-scripts --no-audit --no-fund --cache=/run/browser-cache; \
    rm -rf /run/browser-cache; \
    chmod 0755 node_modules/@agent-browser/cli-linux-x64-gnu/bin/agent-browser; \
    ln -s "$PWD/node_modules/playwright" /usr/libexec/pioneer/playwright; \
    revision=$(jq -er '.browsers[] | select(.name == "chromium-headless-shell").revision' node_modules/playwright-core/browsers.json); \
    shell_dir="browsers/chromium_headless_shell-$revision/chrome-headless-shell-linux64"; \
    mkdir -p "$shell_dir"; \
    ln -s /usr/bin/chromium "$shell_dir/chrome-headless-shell"

COPY --from=policy /policy/pioneer.pp /usr/share/selinux/packages/pioneer.pp
COPY rootfs/ /
COPY --from=utilities /out/ /
COPY VERSION /usr/lib/pioneer-os-version
# The Fedora VM fallback would resize partitions before our layout checks.
RUN set -eux; \
    chmod 0755 /usr/libexec/pioneer /usr/libexec/pioneer/msb; \
    chmod 0755 /usr/bin/chromium /usr/bin/playwright /usr/bin/agent-browser; \
    test -x /usr/lib64/chromium-browser/headless_shell; \
    test -x /usr/bin/busybox.musl.static; \
    fc-cache --system-only; \
    chmod 0644 /usr/libexec/pioneer/msb/gateway.json; \
    semodule -i /usr/share/selinux/packages/pioneer.pp; \
    install -d /etc/sysusers.d; \
    ln -s /dev/null /etc/sysusers.d/postgresql19-pgdg.conf; \
    systemctl mask postgresql-19.service; \
    rmdir /run/postgresql /var/lib/pgsql/19/backups /var/lib/pgsql/19/data /var/lib/pgsql/19; \
    test "$(getent passwd postgres | cut -d: -f7)" = /usr/sbin/nologin; \
    id -nG pioneer | grep -w kvm; \
    rm -rf /run/dnf /run/cloud-init /var/cache/libdnf5 /var/lib/dnf/repos; \
    rm -f /var/log/dnf5.log /var/log/lastlog /var/log/faillog /var/cache/ldconfig/aux-cache; \
    install -d -m 0755 /etc/pioneer; \
    install -d -m 0750 -g pioneer /etc/pioneer/credentials; \
    version=$(cat /usr/lib/pioneer-os-version); \
    sed -i -E '/^(NAME|PRETTY_NAME|VARIANT|VARIANT_ID|IMAGE_ID|IMAGE_VERSION)=/d' /usr/lib/os-release; \
    printf 'NAME="PioneerOS"\nPRETTY_NAME="PioneerOS %s"\nVARIANT="PioneerOS"\nVARIANT_ID=pioneer\nIMAGE_ID=pioneer-os\nIMAGE_VERSION=%s\n' "$version" "$version" >> /usr/lib/os-release; \
    printf 'PioneerOS %s \\n \\l\n' "$version" > /etc/issue; \
    install -d -m 0755 /usr/local/sbin; \
    set -- /usr/lib/modules/*/vmlinuz; test "$#" = 1; test -f "$1"; \
    modules=$(dirname "$1"); \
    dracut --force --no-hostonly --kver "${modules##*/}" "$modules/initramfs.img"; \
    systemctl mask bootc-generic-growpart.service; \
    systemctl enable NetworkManager.service chronyd.service sshd.service cloud-init.target pioneer-platform-check.service pioneer-storage-refresh.timer; \
    systemctl enable pioneer-postgres.service pioneer-kividb.service pioneer-livekit.service

# Inventory the finished host image. Keep the generator out of the booted OS.
RUN --mount=type=bind,source=scripts/generate-capabilities.py,target=/run/generate-capabilities.py \
    --mount=type=bind,source=crates/doctor/agent-tools.txt,target=/run/agent-tools.txt \
    python3 -IB /run/generate-capabilities.py && \
    bootc container lint
