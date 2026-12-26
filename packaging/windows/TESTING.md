# Testing on Windows

The Windows version passes its automatic tests, but nobody has used it on a real computer yet. This takes about 15 minutes.
Use a throwaway key such as `test-key-12345678`, never a real one.

You need Windows 11 with Windows Hello set up (Settings > Accounts > Sign-in options; a
PIN is enough), [Rust](https://rustup.rs) with the C++ build tools it offers, and Node 24.

1. Open a terminal **as administrator** in this folder and run:

       cargo test
       cargo build --release --workspace
       target\release\kilit service install

   Expected: "is running", then a Windows Hello prompt, then "Done". Add the folder it
   names to PATH, sign out and in again, and look for a lock icon near the clock.

2. Open a **normal** terminal in an empty folder and run:

       kilit request TEST_KEY --host httpbin.org

   Expected: a window opens. Paste the test key, press *Save key* and confirm with
   Windows Hello. The command says that `TEST_KEY` is ready.

3. In the same folder:

       kilit run -- node -e "console.log(process.env.TEST_KEY); fetch('https://httpbin.org/headers', { headers: { 'X-Key': process.env.TEST_KEY } }).then(r => r.text()).then(console.log)"

   Expected: first a placeholder, then `"X-Key": "*****************"`. httpbin.org sends
   back what it received, and Kilit hides only the real key like that. So the 17 stars prove
   that the real key was added.

4. These must **fail**, in the normal terminal:

       dir "C:\Program Files\dev.secretbroker\data"
       kilit request TEST_KEY --host example.com     (cancel the Windows Hello prompt)

5. `kilit approve` in a second terminal while a request waits: the same, without the window.

6. `kilit ask TEST_KEY every-run`, then step 3 again.

   Expected: a window asks "Use TEST_KEY for one run?", and the command starts after you
   confirm with Windows Hello. `kilit ask TEST_KEY never` also needs Windows Hello.

7. Click the tray icon, press **+**, choose *Other service*, and save `SECOND_KEY` for
   `example.com` with another made-up key.

   Expected: Windows Hello asks, then the key is in the list and no project uses it.

8. As administrator, `kilit uninstall`, and answer `y`.

   Expected: the tray icon is gone, and a few seconds later so are the folder it names and
   the `api-keys-and-secrets` folders in `.agents\skills` and `.claude\skills` of your home folder.

Please report each step that differs, with the complete message. If the service does not
start, add the output of `sc.exe query secretd`.
