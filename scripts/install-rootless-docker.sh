#!/bin/sh
# Install verified static tools in a private directory, without replacing Docker.
set -eu
test "$#" -eq 1 || { echo 'usage: install-rootless-docker.sh DIRECTORY' >&2; exit 2; }
destination=$1
version=29.10.2
case "$(uname -m)" in
    aarch64|arm64)
        architecture=aarch64
        docker_sha=99b00c61e432feedd1c723fb95c9d8b639e7d46948d527346764f467611d205f
        extras_sha=9cdadfde2a77c27308ed06d0b610e9ddaf8b21449cb38f99f674020de91fc932
        ;;
    x86_64|amd64)
        architecture=x86_64
        docker_sha=6813af07af22b513006ef8c5a06ce9de8e19342274fdd300999ebd11ef5501d9
        extras_sha=6d5c1ca19b94d47a7fe07af0156fb1a228728880d2a45baaa013afa39bf2d200
        ;;
    *) echo 'Unsupported rootless Docker tool architecture' >&2; exit 1 ;;
esac
mkdir -p "$destination/bin"
base="https://download.docker.com/linux/static/stable/$architecture"
curl --fail --silent --show-error --location "$base/docker-$version.tgz" -o "$destination/docker.tgz"
curl --fail --silent --show-error --location "$base/docker-rootless-extras-$version.tgz" -o "$destination/extras.tgz"
printf '%s  %s\n' "$docker_sha" "$destination/docker.tgz" "$extras_sha" "$destination/extras.tgz" | sha256sum --check --strict
tar -xzf "$destination/docker.tgz" -C "$destination/bin" --strip-components=1
tar -xzf "$destination/extras.tgz" -C "$destination/bin" --strip-components=1
"$destination/bin/docker" --version
"$destination/bin/dockerd" --version
