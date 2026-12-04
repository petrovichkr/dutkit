# Mock-стенд v2 на Debian 13

Один запуск [штатного сценария](README.md) с release-бинарниками в чистом
Debian userspace. Нужны Bash, Docker Engine, закреплённый Rust toolchain с
заполненным Cargo cache и локальный `debian:13-slim`. На хосте собираются
бинарники; Python и GNU Screen устанавливаются только в одноразовый образ.
Сборка образа обращается к репозиториям Debian, сам сценарий использует
только loopback. `scratch_parent` указывает на файловую систему с запасом
места для Cargo build; не направляйте его в почти заполненный `/tmp`.

Из корня репозитория:

```bash
bash <<'BASH'
set -euo pipefail
rev=a09a341d5b09c4877b3c4ec68180189ddbf880c3
base=sha256:cf7c9dcedc058a74762f2e1f01f6254e2376f3752452ddb347c1bb2a17618fd7
test "$(docker image inspect -f '{{.Id}}' debian:13-slim)" = "$base"
umask 077
scratch=$(mktemp -d "${scratch_parent:-$HOME}/dutkit-stand-debian.XXXXXXXX")
suffix=${scratch##*.}
name=dutkit-stand-debian-${suffix,,}
tag=dutkit-stand-debian:${suffix,,}
container=
cleanup() {
  local status=$?
  if [[ -n $container ]]; then docker rm -f "$container" || status=1; fi
  if [[ -s $scratch/image.id ]]; then docker image rm --no-prune "$tag" || status=1; fi
  rm -r -- "$scratch" || status=1
  exit "$status"
}
trap cleanup EXIT
mkdir "$scratch"/{source,tmp,image}
git archive "$rev" | tar -xf - -C "$scratch/source"
(
  cd "$scratch/source"
  TMPDIR="$scratch/tmp" CARGO_TARGET_DIR="$scratch/target" \
    timeout --kill-after=8s 600s cargo build --workspace --release --locked --offline
)

cat > "$scratch/image/Dockerfile" <<'DOCKERFILE'
FROM debian:13-slim
LABEL org.dutkit.test="stand-demo-debian"
RUN apt-get -o Acquire::http::Timeout=15 -o Acquire::Retries=0 update && \
    DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::http::Timeout=15 -o Acquire::Retries=0 \
      install -y --no-install-recommends python3 screen libgcc-s1 && \
    groupadd --gid 10001 dutkit-test && \
    useradd --uid 10001 --gid 10001 --no-create-home --home-dir /scratch/work \
      --shell /usr/sbin/nologin dutkit-test
DOCKERFILE
build_proxy=() run_proxy=()
for var in HTTP_PROXY HTTPS_PROXY ALL_PROXY NO_PROXY FTP_PROXY \
           http_proxy https_proxy all_proxy no_proxy ftp_proxy; do
  build_proxy+=(--build-arg "$var=")
  run_proxy+=(--env "$var=")
done
TMPDIR="$scratch/tmp" timeout --kill-after=8s 120s docker build --pull=false --force-rm \
  "${build_proxy[@]}" --iidfile "$scratch/image.id" --tag "$tag" "$scratch/image"

payload=$scratch/payload/scratch
mkdir -p "$payload"/{target/release,tests/clients,tests/stand_demo,work}
cp "$scratch"/target/release/{dutkit,dutkitd} "$payload/target/release/"
cp "$scratch"/source/tests/stand_demo/{demo.py,lab.toml} "$payload/tests/stand_demo/"
cp "$scratch"/source/tests/clients/{run.py,local_llm.py} "$payload/tests/clients/"
tar --format=ustar --owner=10001 --group=10001 --numeric-owner \
  -cf "$scratch/payload.tar" -C "$scratch/payload" scratch

image=$(cat "$scratch/image.id")
printf 'Runtime image: %s\n' "$image"
container=$(docker create --name "$name" --pull=never --network=none --user=10001:10001 \
  --cap-drop=ALL --security-opt=no-new-privileges --pids-limit=256 --memory=2g --cpus=2 \
  --label org.dutkit.test=stand-demo-debian "${run_proxy[@]}" \
  --env TMPDIR=/scratch/work --env HOME=/scratch/work --env LANG=C.UTF-8 \
  "$image" /bin/sh -eu -c '
    cat /etc/debian_version
    uname -m
    getconf GNU_LIBC_VERSION
    python3 --version
    screen --version
    dpkg-query -W python3 screen libgcc-s1
    grep -E "^(CapEff|NoNewPrivs):" /proc/self/status
    python3 -B - <<\PY
import grp, os, pty, pwd, stat

assert pwd.getpwuid(os.getuid()).pw_name == "dutkit-test"
assert grp.getgrgid(os.getgid()).gr_name == "dutkit-test"
master, slave = pty.openpty()
path = os.ttyname(slave)
os.chmod(path, 0o600)
fd = os.open(path, os.O_RDWR | os.O_NOCTTY | os.O_NOFOLLOW)
info = os.fstat(fd)
assert info.st_uid == os.getuid() and stat.S_IMODE(info.st_mode) == 0o600
print(f"dutkit-test {os.getuid()}:{os.getgid()} opened {path} (0600)")
os.close(fd)
os.close(slave)
os.close(master)
PY
    test -w "$TMPDIR"
    test ! -e /tmp/opencode
    cd /scratch
    sha256sum target/release/dutkit target/release/dutkitd
    timeout --kill-after=8s 100s python3 -B tests/stand_demo/demo.py \
      --dutkit target/release/dutkit --dutkitd target/release/dutkitd
    test -z "$(ls -A "$TMPDIR")"
    printf "Runtime scratch empty after demo\n"
  ')
docker inspect -f 'Network={{.HostConfig.NetworkMode}} Privileged={{.HostConfig.Privileged}} Devices={{json .HostConfig.Devices}} Binds={{json .HostConfig.Binds}} Mounts={{json .Mounts}} CapDrop={{json .HostConfig.CapDrop}} SecurityOpt={{json .HostConfig.SecurityOpt}}' "$container"
docker cp --archive - "$container:/" < "$scratch/payload.tar"
status=0
timeout --kill-after=8s 120s docker start -a "$container" || status=$?
docker inspect -f 'ExitCode={{.State.ExitCode}} OOMKilled={{.State.OOMKilled}} State={{.State.Status}}' "$container"
exit "$status"
BASH
```

Файлы сценария и бинарники передаются через `docker cp`. Нет bind mounts,
host-устройств, Docker socket, опубликованных портов или `privileged`.
Гостевой `/dev/pts` предоставляет виртуальные PTY. Временные credentials,
сокеты Screen и runtime размещаются в `/scratch/work`; trap удаляет только
названные ресурсы этого запуска, без `prune`.

## Результат 2026-12-04

**PASS** на `a09a341`: Debian **13.8** trixie (x86_64), glibc **2.41**,
Python **3.13.5**, GNU Screen **4.09.01** (`screen 4.9.1-3`), Docker **29.9.3**,
Rust **1.88.0**. Образ прогона:
`sha256:8f72898f24e51ed3b0a56148d5f5759e4d16c9104da8ae2cbd8197c320c723eb`.

- `getpwuid` и `getgrgid` вернули `dutkit-test` для `10001:10001`; учётка
  открыла свой виртуальный PTY с режимом `0600`. На базовом образе без этой
  записи Screen завершался с `getpwuid() can't identify your account!`.
- В обоих проходах Bob получил `BUSY` при попытке аренды и `FORBIDDEN` при
  попытке открыть UART по аренде Alice. После явного release и серверного
  TTL в 15 секунд Screen завершился без сигнала сценария, старый дескриптор
  Alice давал `EIO`/EOF, повторный attach — `LEASE_EXPIRED`, а Bob получил
  новую аренду и обменялся свежими байтами через Screen.
- `PASS: product mock stand handoff by release and TTL`, exit `0`,
  `OOMKilled=false`. Каталог `/scratch/work` опустел после завершения.
  Контейнеры, тестовый образ и scratch на хосте удалены. `demo.py` и
  продуктовые исходники для прогона не менялись.

SHA-256 release-бинарников:

```text
f29703c2871dc3321fc158dfbade324d409cd1d14eb7ac1108d59c93c1726dfe  dutkit
d6fbcadf50362485be47ca9b5cd8f2bed67da7b70b7d27dbaf2da4a99b3ede3f  dutkitd
```
