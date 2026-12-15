# Five independent Linux workers. Use a private, writable scratch directory.
.DEFAULT_GOAL := build
.NOTPARALLEL:
.PHONY: doctor build rust go zig check check-rust check-go check-zig dist install

JOBS ?= 4
BUILD_DIR ?= $(CURDIR)/build
OUT := $(abspath $(BUILD_DIR))
BIN := $(OUT)/bin
PREFIX ?= /usr/local
VERSION := $(shell sed -n 's/^version = "\([0-9.]*\)"$$/\1/p' mfn-core/Cargo.toml)
PACKAGE := mfn-v$(VERSION)-linux-x86_64
WORKERS := $(addprefix $(BIN)/,ifr dsr alm cpe psr)
export CARGO_TARGET_DIR := $(OUT)/cargo
export CARGO_BUILD_BUILD_DIR := $(OUT)/cargo-intermediate
export CARGO_BUILD_JOBS := $(JOBS)
export RUST_TEST_THREADS := $(JOBS)
export GOMAXPROCS := $(JOBS)
export GOCACHE := $(OUT)/go-cache
export CGO_ENABLED := 1
ZIG_FLAGS := -j$(JOBS) -Doptimize=ReleaseSafe --prefix "$(OUT)/zig" \
             --cache-dir "$(OUT)/zig-local" --global-cache-dir "$(OUT)/zig-global"

doctor:
	@test "$$(uname -sm)" = "Linux x86_64" || { echo "Requires Linux x86-64" >&2; exit 1; }
	@case "$$TMPDIR" in /tmp|/tmp/*|/) exit 1;; /*) test -d "$$TMPDIR" && test -w "$$TMPDIR";; \
		*) echo "Set TMPDIR to an absolute writable scratch directory" >&2; exit 1;; esac
	@test -f /usr/include/lmdb.h || { echo "Install LMDB development headers" >&2; exit 1; }
	@command -v cc >/dev/null
	@command -v strip >/dev/null
	@test -n "$(VERSION)"
	@rustc --version | grep '^rustc 1\.98\.1 '
	@cargo --version
	@go version | grep ' go1\.27\.2 '
	@zig version | grep -x '0\.16\.0'

build: rust go zig

$(BIN): | doctor
	@mkdir -p "$@"

rust: doctor | $(BIN)
	CFLAGS="$$CFLAGS -ffile-prefix-map=$${CARGO_HOME:-$$HOME/.cargo}=cargo" \
	RUSTFLAGS="$$RUSTFLAGS --remap-path-prefix=$(CURDIR)=. --remap-path-prefix=$${CARGO_HOME:-$$HOME/.cargo}=cargo" \
		cargo build --release --workspace --bins --locked
	install -m755 "$(CARGO_TARGET_DIR)/release/layer2_socket_server" "$(BIN)/dsr"
	install -m755 "$(CARGO_TARGET_DIR)/release/layer4_socket_server" "$(BIN)/cpe"
	install -m755 "$(CARGO_TARGET_DIR)/release/layer5_socket_server" "$(BIN)/psr"

go: doctor | $(BIN)
	cd layer3-go-alm && go build -p $(JOBS) -mod=readonly -trimpath -buildvcs=false -o "$(BIN)/alm" .

zig: doctor | $(BIN)
	cd layer1-zig-ifr && env -u DESTDIR zig build $(ZIG_FLAGS)
	install -s -m755 "$(OUT)/zig/bin/ifr_socket_server" "$(BIN)/ifr"

check: check-rust check-go check-zig

check-rust: doctor
	cargo clippy --workspace --all-targets --all-features --locked --no-deps -- -D warnings
	cargo test --workspace --all-features --locked --no-fail-fast

check-go: doctor
	@command -v strace >/dev/null
	cd layer3-go-alm && go vet -mod=readonly ./...
	@set -eu; scratch=$$(mktemp -d "$$TMPDIR/alm.XXXXXX"); \
		trap 'rm -rf -- "$$scratch"' EXIT; \
		unset QA_CONTEND_DIR QA_L13_CHILD_DIR; \
		cd layer3-go-alm && QA_DIR="$$scratch" go test -mod=readonly -count=1 -race ./...

check-zig: doctor
	@set -eu; scratch=$$(mktemp -d "$$TMPDIR/ifr.XXXXXX"); \
		trap 'rm -rf -- "$$scratch"' EXIT; \
		cd layer1-zig-ifr && env -u DESTDIR zig build test $(ZIG_FLAGS) -Dtest-scratch="$$scratch" --summary all

dist: build
	@if grep -alF -e "$(CURDIR)/" -e "$(OUT)/" -e "$${CARGO_HOME:-$$HOME/.cargo}/" $(WORKERS); then \
		echo "Refusing archive: local path in worker" >&2; exit 1; else test "$$?" -eq 1; fi
	@set -eu; tmp=$$(mktemp -d "$$TMPDIR/mfn.XXXXXX"); \
		trap 'rm -rf -- "$$tmp"' EXIT; \
		install -d -m755 "$$tmp/$(PACKAGE)/bin" "$(OUT)/dist"; \
		install -m755 $(WORKERS) "$$tmp/$(PACKAGE)/bin/"; \
		install -m644 LICENSE "$$tmp/$(PACKAGE)/"; \
		cd "$(OUT)/dist"; \
		tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
			-czf "$(PACKAGE).tar.gz" -C "$$tmp" "$(PACKAGE)"; \
		sha256sum "$(PACKAGE).tar.gz" > "$(PACKAGE).tar.gz.sha256"

install: build
	install -d "$(DESTDIR)$(PREFIX)/bin" "$(DESTDIR)$(PREFIX)/share/licenses/mfn"
	install -m755 $(WORKERS) "$(DESTDIR)$(PREFIX)/bin/"
	install -m644 LICENSE "$(DESTDIR)$(PREFIX)/share/licenses/mfn/"
