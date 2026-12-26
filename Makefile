include brand.env

ifeq ($(shell uname),Darwin)

# Programs are signed ad hoc, which needs no Apple developer account. Set SIGN_ID to a code
# signing identity to use that instead.
SIGN_ID ?= -

BUNDLE = target/$(BRAND_NAME).app
# The program that asks for Touch ID has its own bundle, because macOS shows the name and
# icon of the program that asks.
APPROVER = $(BUNDLE)/Contents/Helpers/$(BRAND_NAME).app
SIGN = codesign --force --options runtime -s "$(SIGN_ID)"

# $(call bundle,PATH,PROGRAM,IDENTIFIER,FILE)
# macOS tells people which files run in the background, so these have names for people.
# crates/cli/src/service/macos.rs has them, too.
define bundle
	mkdir -p "$(1)/Contents/MacOS" "$(1)/Contents/Resources"
	cp target/release/$(2) "$(1)/Contents/MacOS/$(4)"
	cp packaging/macos/AppIcon.icns "$(1)/Contents/Resources/"
	sed -e 's/@NAME@/$(BRAND_NAME)/' -e 's/@EXECUTABLE@/$(4)/' -e 's/@ID@/$(3)/' packaging/macos/Info.plist > "$(1)/Contents/Info.plist"
endef

build:
	cargo build --release --workspace
	sed 's/@ID@/$(BRAND_ID)/' packaging/macos/approver.swift > target/release/approver.swift
	swiftc -O -target $(shell uname -m)-apple-macos13 target/release/approver.swift -o target/release/approver
	rm -rf "$(BUNDLE)"
	$(call bundle,$(BUNDLE),kilit-app,$(BRAND_ID).app,$(BRAND_NAME) App)
	$(call bundle,$(APPROVER),approver,$(BRAND_ID).approver,$(BRAND_NAME) Touch ID)
	cp target/release/kilit "$(BUNDLE)/Contents/MacOS/"
	cp target/release/secretd "$(BUNDLE)/Contents/MacOS/$(BRAND_NAME) Service"
	$(SIGN) --identifier $(BRAND_ID).cli "$(BUNDLE)/Contents/MacOS/kilit"
	$(SIGN) --identifier $(BRAND_ID).secretd "$(BUNDLE)/Contents/MacOS/$(BRAND_NAME) Service"
	$(SIGN) --launch-constraint-parent packaging/macos/launch.plist "$(APPROVER)"
	$(SIGN) "$(BUNDLE)"

# Explains why it needs an administrator's password, and then macOS asks for it.
install: build
	"$(BUNDLE)/Contents/MacOS/kilit" service install

# Asks before it deletes saved keys. Run it before changing the name in brand.env.
uninstall:
	/usr/local/bin/$(BRAND_COMMAND) uninstall

else

# Linux. On Windows, see the README.
build:
	cargo build --release --workspace

install: build
	sudo target/release/kilit service install

# Asks before it deletes saved keys. Run it before changing the name in brand.env.
uninstall:
	$(BRAND_COMMAND) uninstall

endif

test:
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings
	cargo test --workspace

.PHONY: build install uninstall test
