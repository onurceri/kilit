# Kilit for macOS

For macOS 13 or later. Rust is not needed.

Check the download first, in the folder where it is:

    shasum -a 256 -c kilit-*.tar.gz.sha256

If macOS says that it cannot check the app for malicious software, this build is not
notarized by Apple. Do not turn off a protection of macOS for it: build Kilit from its source
instead, or wait for a notarized build.

## Install or update

In this folder:

    ./Kilit.app/Contents/MacOS/kilit service install

macOS asks for an administrator's password, because the programs and your saved keys are kept
where an agent cannot change them. Afterwards you can delete this folder. Saved keys stay after
an update, and Kilit asks for Touch ID once before it uses them again. Then teach your agents,
once:

    kilit setup

## Remove

    kilit uninstall

It asks whether to delete the saved keys, too.
