#!/usr/bin/env bash
# Run from the repository root with a local Docker Engine and release binaries.
set -euo pipefail

bin=$(realpath "${1:-target/release}")
base=sha256:cf7c9dcedc058a74762f2e1f01f6254e2376f3752452ddb347c1bb2a17618fd7
test "$(docker image inspect -f '{{.Id}}' debian:13-slim)" = "$base"

tag=dutkit-stand-multi-user:$(cat /proc/sys/kernel/random/uuid)
container=
built=false
cleanup() {
    local status=$?
    if [[ -n $container ]]; then docker rm -f "$container" >/dev/null || status=1; fi
    if $built; then docker image rm --no-prune "$tag" >/dev/null || status=1; fi
    exit "$status"
}
trap cleanup EXIT

build_proxy=() run_proxy=()
for var in HTTP_PROXY HTTPS_PROXY ALL_PROXY NO_PROXY FTP_PROXY \
           http_proxy https_proxy all_proxy no_proxy ftp_proxy; do
    build_proxy+=(--build-arg "$var=")
    run_proxy+=(--env "$var=")
done
timeout --kill-after=8s 120s docker build --pull=false --force-rm \
    "${build_proxy[@]}" --tag "$tag" - <<'DOCKERFILE'
FROM debian:13-slim
RUN apt-get -o Acquire::http::Timeout=15 -o Acquire::Retries=0 update && \
    DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::http::Timeout=15 -o Acquire::Retries=0 \
      install -y --no-install-recommends python3 screen libgcc-s1 && \
    for pair in alice:10001 bob:10002 gateway:10003; do \
      user=${pair%:*}; uid=${pair#*:}; \
      groupadd --gid "$uid" "$user" && \
      useradd --uid "$uid" --gid "$uid" --no-create-home --home-dir "/work/$user" \
        --shell /usr/sbin/nologin "$user" || exit 1; \
    done
RUN mkdir -p /opt/stand_demo /opt/clients /work
DOCKERFILE
built=true
image=$(docker image inspect -f '{{.Id}}' "$tag")
printf 'Runtime image: %s\n' "$image"

container=$(docker create --pull=never --network=none --user=0:0 \
    --cap-drop=ALL --cap-add=CHOWN --cap-add=SETUID --cap-add=SETGID --cap-add=KILL \
    --security-opt=no-new-privileges --pids-limit=256 --memory=2g --cpus=2 \
    "${run_proxy[@]}" "$image" /bin/sh -eu -c '
      cat /etc/debian_version
      uname -m
      getconf GNU_LIBC_VERSION
      dpkg-query -W python3 screen libgcc-s1
      sha256sum /opt/dutkit /opt/dutkitd
      exec timeout --kill-after=8s 60s python3 -B /opt/stand_demo/multi_user.py
    ')
docker inspect -f 'Network={{.HostConfig.NetworkMode}} Privileged={{.HostConfig.Privileged}} Devices={{json .HostConfig.Devices}} Binds={{json .HostConfig.Binds}} Mounts={{json .Mounts}} CapDrop={{json .HostConfig.CapDrop}} CapAdd={{json .HostConfig.CapAdd}} SecurityOpt={{json .HostConfig.SecurityOpt}}' "$container"
for binary in dutkit dutkitd; do docker cp "$bin/$binary" "$container:/opt/$binary"; done
for file in demo.py lab.toml multi_user.py; do
    docker cp "tests/stand_demo/$file" "$container:/opt/stand_demo/$file"
done
for file in run.py local_llm.py; do docker cp "tests/clients/$file" "$container:/opt/clients/$file"; done
status=0
timeout --kill-after=8s 80s docker start -a "$container" || status=$?
docker inspect -f 'ExitCode={{.State.ExitCode}} OOMKilled={{.State.OOMKilled}} State={{.State.Status}}' "$container"
exit "$status"
