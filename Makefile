.PHONY: check check-images regression format-check lint build vulnerability workflows docs docker-build

VERSION ?= local

check: format-check lint build vulnerability workflows docs

check-images: check docker-build

regression:
	./testdata/native-regression.sh

format-check:
	cargo fmt --all -- --check

lint:
	cargo clippy --locked -- -D warnings

build:
	BRIDGE_VERSION="$(VERSION)" cargo build --locked --release

vulnerability:
	cargo-audit audit --file Cargo.lock

workflows:
	# v1.7.12 predates GitHub's queue property.
	actionlint -ignore '^unexpected key "queue" for "concurrency" section\.'
	shellcheck testdata/runtime-smoke.sh testdata/rootless-smoke.sh scripts/setup-rootless-ci.sh scripts/install-rootless-docker.sh testdata/release-registry.sh testdata/native-regression.sh testdata/container-build-audit.sh

docs:
	python3 scripts/check-doc-links.py

docker-build:
	@case "$$(uname -m)" in x86_64) host=amd64 ;; aarch64|arm64) host=arm64 ;; *) echo 'Unsupported host architecture' >&2; exit 1 ;; esac; \
	for arch in amd64 arm64; do \
		DOCKER_BUILDKIT=1 docker build --platform=linux/$$arch \
			--build-arg VERSION="$(VERSION)" -t sonarr-anime-bridge:check-$$arch . || exit 1; \
	done; \
	version=$$(docker run --rm --platform=linux/$$host sonarr-anime-bridge:check-$$host --version) || exit 1; \
	test "$$version" = "$(VERSION)" || { echo "Unexpected native version: $$version" >&2; exit 1; }
	sh testdata/container-build-audit.sh
