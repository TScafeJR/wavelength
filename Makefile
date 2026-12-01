# Common tasks for wavelength. Run `make` or `make help` to list them.

FIXTURES := $(wildcard fixtures/*.html)
REPORT   := report
# Where cargo builds, which may be shared by every checkout (`build.target-dir` in a cargo
# config, or CARGO_TARGET_DIR). The programs built beside the browser go there too, so that it
# finds them next to itself.
TARGET   := $(or $(shell cargo metadata --no-deps --format-version 1 2>/dev/null | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p'),target)
BIN      := $(TARGET)/release/wavelength
VERSION  := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

# The browser window needs a display, and JavaScript a large prebuilt library, so they
# are only built in on macOS. Override with `make build FEATURES=--features=window`.
ifeq ($(shell uname),Darwin)
FEATURES := --features window,js
LISTENER := $(TARGET)/release/wavelength-listen
DRAWER   := $(TARGET)/release/wavelength-pdf
PICTURE  := $(TARGET)/release/wavelength-picture
MEDIA    := $(TARGET)/release/wavelength-media
endif

# The macOS app bundle. Override APP_DIR to install somewhere else,
# for example `make build APP_DIR=~/Applications`.
APP_NAME := Wavelength.app
APP      := $(TARGET)/$(APP_NAME)
APP_DIR  := /Applications
ICONSET  := $(TARGET)/icon.iconset

.DEFAULT_GOAL := help
.PHONY: help build binary browse app install uninstall icon debug test parity compare report render fmt lint check clean

help: ## List the available targets
	@awk 'BEGIN {FS = ":.*## "} /^[a-z-]+:.*## / {printf "  %-10s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

ifeq ($(shell uname),Darwin)
build: install ## Build the optimised binary and, on macOS, install Wavelength.app
else
build: binary
endif

binary: $(LISTENER) $(DRAWER) $(PICTURE) $(MEDIA) ## Build only the optimised binary at target/release/wavelength
	cargo build --release --locked $(FEATURES)

# What listens to the microphone for pages that take speech. It is a program of its
# own because it needs Apple's frameworks. Without a Swift compiler it is left out.
$(TARGET)/release/wavelength-listen: macos/listen.swift macos/listen.plist
	@mkdir -p $(TARGET)/release
	@if command -v swiftc >/dev/null 2>&1; then \
		swiftc -O -o $@ macos/listen.swift -Xlinker -sectcreate -Xlinker __TEXT \
			-Xlinker __info_plist -Xlinker macos/listen.plist && \
		codesign --force --sign - $@; \
	else \
		echo "no Swift compiler: pages will not be able to take speech"; \
	fi

# What draws PDFs, with Apple's PDFKit. Without a Swift compiler it is left out, too.
$(TARGET)/release/wavelength-pdf: macos/pdf.swift
	@mkdir -p $(TARGET)/release
	@if command -v swiftc >/dev/null 2>&1; then \
		swiftc -O -o $@ macos/pdf.swift && codesign --force --sign - $@; \
	else \
		echo "no Swift compiler: PDFs will not be shown"; \
	fi

# What decodes AVIF and HEIC pictures, with Apple's ImageIO. Without a Swift compiler those
# pictures are not shown.
$(TARGET)/release/wavelength-picture: macos/picture.swift
	@mkdir -p $(TARGET)/release
	@if command -v swiftc >/dev/null 2>&1; then \
		swiftc -O -o $@ macos/picture.swift && codesign --force --sign - $@; \
	else \
		echo "no Swift compiler: AVIF and HEIC pictures will not be shown"; \
	fi

# What plays video and sound, with Apple's AVFoundation. Without a Swift compiler media
# elements do not play.
$(TARGET)/release/wavelength-media: macos/media.swift
	@mkdir -p $(TARGET)/release
	@if command -v swiftc >/dev/null 2>&1; then \
		swiftc -O -o $@ macos/media.swift && codesign --force --sign - $@; \
	else \
		echo "no Swift compiler: video and sound will not play"; \
	fi

app: binary ## Assemble the macOS app bundle at target/Wavelength.app
	rm -rf $(TARGET)/$(APP_NAME)
	mkdir -p $(APP)/Contents/MacOS $(APP)/Contents/Resources
	sed 's/__VERSION__/$(VERSION)/g' macos/Info.plist > $(APP)/Contents/Info.plist
	cp macos/launcher $(BIN) $(APP)/Contents/MacOS/
	@if [ -f $(LISTENER) ]; then cp $(LISTENER) $(APP)/Contents/MacOS/; fi
	@if [ -f $(DRAWER) ]; then cp $(DRAWER) $(APP)/Contents/MacOS/; fi
	@if [ -f $(PICTURE) ]; then cp $(PICTURE) $(APP)/Contents/MacOS/; fi
	@if [ -f $(MEDIA) ]; then cp $(MEDIA) $(APP)/Contents/MacOS/; fi
	cp macos/icon.icns $(APP)/Contents/Resources/icon.icns
	@# Signed without an identity, which is enough for the system to remember what it may use.
	codesign --force --deep --sign - $(APP)

install: app ## Copy Wavelength.app into APP_DIR (default: /Applications)
	@test -d "$(APP_DIR)" || { echo "APP_DIR does not exist: $(APP_DIR)"; exit 1; }
	@# macOS warns when a terminal changes an app that has already been opened,
	@# so the installed copy is only touched when the build differs from it.
	@if diff -rq $(APP) "$(APP_DIR)/$(APP_NAME)" >/dev/null 2>&1; then \
		echo "$(APP_DIR)/$(APP_NAME) is already up to date"; \
	else \
		ditto $(APP) "$(APP_DIR)/$(APP_NAME)" && echo "installed $(APP_DIR)/$(APP_NAME)"; \
	fi

uninstall: ## Remove Wavelength.app from APP_DIR
	@test -n "$(APP_DIR)" || { echo "APP_DIR is empty"; exit 1; }
	rm -rf "$(APP_DIR)/$(APP_NAME)"

icon: ## Regenerate macos/icon.icns from the SVG (needs rsvg-convert and iconutil)
	mkdir -p $(ICONSET)
	for size in 16 32 128 256 512; do \
		rsvg-convert -w $$size -h $$size macos/app-icon.svg -o $(ICONSET)/icon_$${size}x$${size}.png; \
		rsvg-convert -w $$((size * 2)) -h $$((size * 2)) macos/app-icon.svg -o $(ICONSET)/icon_$${size}x$${size}@2x.png; \
	done
	iconutil -c icns $(ICONSET) -o macos/icon.icns

browse: binary ## Open the browser window: make browse [URL="google.com example.com"]
	$(BIN) browse $(URL)

debug: ## Build an unoptimised binary, which compiles faster
	cargo build --locked $(FEATURES)

test: ## Run the unit tests and the doc example
	cargo test --locked $(FEATURES)

parity: ## Run every test, including the one that checks fixtures against Chrome
	cargo test --locked $(FEATURES) -- --include-ignored

compare: binary ## Compare the fixtures against Chrome and write the report
	$(BIN) compare $(FIXTURES) --out $(REPORT)

report: compare ## Run the comparison, then open the report (macOS)
	open $(REPORT)/index.html

render: binary ## Render one page: make render PAGE=fixtures/blocks.html [OUT=render.png]
	@test -n "$(PAGE)" || { echo "usage: make render PAGE=path/to/page.html [OUT=render.png]"; exit 1; }
	$(BIN) render $(PAGE) --out $(or $(OUT),render.png)

fmt: ## Format the code
	cargo fmt

lint: ## Check formatting and run clippy with warnings as errors
	cargo fmt --check
	cargo clippy --locked --all-targets $(FEATURES) -- -D warnings

check: lint parity ## Everything CI runs, plus the Chrome parity test

clean: ## Remove build output and generated reports
	cargo clean
	rm -rf report render.png
