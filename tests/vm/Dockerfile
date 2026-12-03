ARG BASE_IMAGE
FROM ${BASE_IMAGE}
LABEL org.dutkit.test="vm"
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    qemu-system-x86 qemu-utils openssh-client genisoimage python3 ca-certificates \
    && rm -rf /var/lib/apt/lists/*
RUN install -d -m 0755 /opt/vm && install -d -m 0700 -o 10001 -g 10001 /fixture
COPY image_source.py /opt/vm/
RUN python3 -B /opt/vm/image_source.py
RUN groupadd --gid 10001 vmtester && useradd --uid 10001 --gid 10001 --no-create-home --shell /usr/sbin/nologin vmtester \
    && chown 10001:10001 /opt/vm/base.qcow2 && chmod 0400 /opt/vm/base.qcow2
RUN install -d -m 0755 /opt/vm/packages/partial && apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get -y --no-install-recommends --download-only \
       -o Dir::State::status=/dev/null -o Dir::Cache::archives=/opt/vm/packages install tmux \
    && rm -rf /opt/vm/packages/partial /opt/vm/packages/lock /var/lib/apt/lists/*
RUN install -d -m 0755 /opt/vm/nat-packages/partial && apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get -y --no-install-recommends --download-only \
       -o Dir::State::status=/dev/null -o Dir::Cache::archives=/opt/vm/nat-packages install nftables \
    && rm -rf /opt/vm/nat-packages/partial /opt/vm/nat-packages/lock /var/lib/apt/lists/*
COPY harness.py guest.py lab.toml lan.py lan_guest.py nat.py nat_guest.py /opt/vm/
USER 10001:10001
WORKDIR /fixture
