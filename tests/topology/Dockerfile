ARG BASE_IMAGE
FROM ${BASE_IMAGE}
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends openssh-server openssh-client python3 iproute2 nftables socat tmux ca-certificates libgcc-s1 && rm -rf /var/lib/apt/lists/*
RUN useradd --uid 10001 --create-home --shell /bin/sh fixture && useradd --uid 10002 --create-home --shell /bin/sh machine && passwd -d fixture && passwd -d machine && mkdir -p /run/sshd /fixture && chmod 700 /fixture
RUN rm -f /etc/ssh/ssh_host_rsa_key /etc/ssh/ssh_host_rsa_key.pub /etc/ssh/ssh_host_ecdsa_key /etc/ssh/ssh_host_ecdsa_key.pub /etc/ssh/ssh_host_ed25519_key /etc/ssh/ssh_host_ed25519_key.pub
CMD ["sleep", "infinity"]
