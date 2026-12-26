# Kilit for Linux

You need systemd and polkit (Debian and Ubuntu: `apt install polkitd`). Rust is not needed.
Check the download first, in the folder where it is:

    sha256sum -c kilit-*.tar.gz.sha256

## Install or update

In this folder:

    sudo ./kilit service install
    kilit setup

The second command teaches your agents, and is needed only once. Saved keys stay after an update.

## Remove

    kilit uninstall

Run it without `sudo`. It asks whether to delete the saved keys, too.
