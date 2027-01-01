# Fedora 44 bootc, linux/amd64
FROM quay.io/fedora/fedora-bootc@sha256:0c0b2ac26259ac2c9bb10106d87ed5ac27a53c043ea81a53fc008f5bcf1b27cf AS base

FROM base AS policy
RUN dnf -y --setopt=install_weak_deps=False install make selinux-policy-devel
WORKDIR /policy
COPY selinux/ ./
RUN make -f /usr/share/selinux/devel/Makefile pioneer.pp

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
      e2fsprogs xfsprogs util-linux kmod procps-ng iproute /run/assets/pg-*.rpm; \
    dnf clean all; \
    install -d /usr/libexec/pioneer/msb; \
    install -m 0755 /run/assets/msb /run/assets/agentd /usr/libexec/pioneer/msb/; \
    install -m 0644 /run/assets/libkrunfw.so /usr/libexec/pioneer/msb/; \
    ln -s /usr/libexec/pioneer/msb/msb /usr/bin/msb; \
    install -m 0755 /run/assets/kividb/kividb /run/assets/livekit/livekit-server /usr/libexec/pioneer/; \
    install -D -m 0644 -t /usr/share/licenses/kividb /run/assets/kividb/LICENSE /run/assets/kividb/NOTICE /run/assets/kividb-source.tar.gz; \
    install -D -m 0644 -t /usr/share/licenses/livekit /run/assets/livekit/LICENSE; \
    command -v growpart; command -v sfdisk; command -v xfs_growfs

COPY --from=policy /policy/pioneer.pp /usr/share/selinux/packages/pioneer.pp
COPY rootfs/ /
COPY VERSION /usr/lib/pioneer-os-version
# The Fedora VM fallback would resize partitions before our layout checks.
RUN set -eux; \
    chmod 0755 /usr/libexec/pioneer /usr/libexec/pioneer/msb; \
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
    systemctl enable NetworkManager.service chronyd.service sshd.service cloud-init.target pioneer-platform-check.service; \
    systemctl enable pioneer-postgres.service pioneer-kividb.service pioneer-livekit.service

# Inventory the finished host image. Keep the generator out of the booted OS.
RUN --mount=type=bind,source=scripts/generate-capabilities.py,target=/run/generate-capabilities.py \
    python3 -IB /run/generate-capabilities.py && \
    bootc container lint
