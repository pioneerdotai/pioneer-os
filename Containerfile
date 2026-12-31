# Fedora 44 bootc, linux/amd64
FROM quay.io/fedora/fedora-bootc@sha256:e8141911efad727edbdcb2b141d03e4693eebe4ab1fa7a55d6e6053a530ee5d9
LABEL org.opencontainers.image.title="Pioneer OS" \
      org.opencontainers.image.source="https://github.com/pioneerdotai/pioneer-os"

RUN --mount=type=bind,source=.build,target=/run/assets \
    set -eux; \
    dnf -y --setopt=install_weak_deps=False install \
      NetworkManager chrony openssh-server cloud-init cloud-utils-growpart \
      python3 shadow-utils sudo selinux-policy-targeted policycoreutils \
      xfsprogs kmod procps-ng iproute /run/assets/nono.rpm; \
    dnf clean all; \
    install -d /usr/libexec/pioneer/msb; \
    install -m 0755 /run/assets/msb /run/assets/agentd /usr/libexec/pioneer/msb/; \
    install -m 0644 /run/assets/libkrunfw.so /usr/libexec/pioneer/msb/; \
    ln -s /usr/libexec/pioneer/msb/msb /usr/bin/msb; \
    msb --version; nono --version

COPY rootfs/ /
COPY VERSION /usr/lib/pioneer-os-version
RUN set -eux; \
    for name in pioneer postgres kividb livekit; do \
      home=/var/lib/pioneer-$name; \
      if [ "$name" = pioneer ]; then home=/var/lib/pioneer-agents; fi; \
      useradd -r -U -M -d "$home" -s /usr/sbin/nologin "$name"; \
    done; \
    usermod -aG kvm pioneer; \
    install -d -m 0755 /etc/pioneer; \
    install -d -m 0750 -g pioneer /etc/pioneer/credentials; \
    version=$(cat /usr/lib/pioneer-os-version); \
    sed -i -E '/^(NAME|PRETTY_NAME|VARIANT|VARIANT_ID|IMAGE_ID|IMAGE_VERSION)=/d' /usr/lib/os-release; \
    printf 'NAME="Pioneer OS"\nPRETTY_NAME="Pioneer OS %s"\nVARIANT="Pioneer OS"\nVARIANT_ID=pioneer\nIMAGE_ID=pioneer-os\nIMAGE_VERSION=%s\n' "$version" "$version" >> /usr/lib/os-release; \
    printf 'Pioneer OS %s \\n \\l\n' "$version" > /etc/issue; \
    echo pioneer-os > /etc/hostname; \
    systemctl enable NetworkManager.service chronyd.service sshd.service cloud-init.target pioneer-platform-check.service; \
    bootc container lint
