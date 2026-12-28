# `make help` lists the targets. TARGET=<rust triple> cross-compiles.
CARGO ?= cargo
TARGET ?=
PREFIX ?= $(HOME)/.local
PKGS = -p motifd -p motifwall-cli -p motifwall-gui
FLAGS = $(if $(TARGET),--target $(TARGET))
OUT = target/$(if $(TARGET),$(TARGET)/)release
EXT = $(HOME)/.local/share/gnome-shell/extensions/motifwall@local

.PHONY: help build release test run gui bench package rpm install uninstall extension clean

help:  ## Show this list
	@grep -E '^[a-z]+:.*##' $(MAKEFILE_LIST) | sed 's/:.*##/\t/'

build:  ## Debug build
	$(CARGO) build $(PKGS) $(FLAGS)

release:  ## Optimised build
	$(CARGO) build --release $(PKGS) $(FLAGS)

test:  ## Run all tests
	$(CARGO) test --workspace

run: release  ## Start the wallpaper daemon
	$(OUT)/motifd

gui: release  ## Open the settings window
	$(OUT)/motifwall-gui

bench: release  ## Measure resource use: make bench VIDEO=file
	bench/bench.py "$(VIDEO)"

package:  ## Build the .deb into dist/
	TARGET=$(TARGET) ./packaging/build-deb.sh

rpm:  ## Build the .rpm into dist/ (on Fedora)
	./packaging/build-rpm.sh

install: release extension  ## Install for this user into PREFIX
	install -Dm755 $(OUT)/motifd $(PREFIX)/bin/motifd
	install -Dm755 $(OUT)/motifwall $(PREFIX)/bin/motifwall
	install -Dm755 $(OUT)/motifwall-gui $(PREFIX)/bin/motifwall-gui
	install -Dm755 packaging/motifwall-open $(PREFIX)/bin/motifwall-open

extension:  ## Install the GNOME extension for this user
	mkdir -p $(EXT)
	cp gnome-extension/motifwall@local/* $(EXT)/
	@gnome-extensions enable motifwall@local 2>/dev/null || echo "Log out and back in, then: gnome-extensions enable motifwall@local"

uninstall:  ## Remove what `make install` added
	rm -f $(PREFIX)/bin/motifd $(PREFIX)/bin/motifwall $(PREFIX)/bin/motifwall-gui $(PREFIX)/bin/motifwall-open
	rm -rf $(EXT)

clean:  ## Remove build output and packages
	$(CARGO) clean
	rm -rf dist
