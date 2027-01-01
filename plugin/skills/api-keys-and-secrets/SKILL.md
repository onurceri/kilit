---
name: api-keys-and-secrets
description: Get and use API keys, tokens and other credentials without seeing them. Use whenever code, a command or a service needs a secret, when an environment variable such as OPENAI_API_KEY is missing, when a .env file contains secret:// values, or when the user wants to give you a key.
---

# API keys and other secrets

Never ask for a secret in chat, write one to a file or try to read one. The human
enters it in a separate window, and you only ever handle a placeholder.

1. `kilit list` shows what this project can already use.
2. `kilit request NAME --host HOST` asks the human for one, for example
   `kilit request FAL_KEY --host "*.fal.run"`. Ask only for the hosts that the
   code calls; separate several with commas. If it says it is still waiting, tell
   the human and run the same command again. If they declined, do not ask again.
3. `kilit run -- COMMAND` starts any command that needs the secret, for example
   `kilit run -- npm run dev`. Without it, requests fail to authenticate.

The request adds `NAME=secret://NAME` to `.env.local`. Code reads the environment
variable as usual. A value like `placeholder_not_a_real_key_…` is correct: the real
one replaces it in HTTPS authentication headers, such as `Authorization` or `X-Api-Key`,
on the way to the approved hosts. The same happens to `secret://NAME`, which code sees
that reads `.env.local` itself. So do not send it in a URL, a body or another header.

For another key per environment or project under the same variable, name the key for
it: `kilit request FAL_STAGING --as FAL_KEY --env-file .env.staging --host fal.run`,
then `kilit run --env-file .env.staging -- COMMAND`. Only the named files are read;
`--env-file` can be repeated, and `kilit list` takes it too.

When something fails:

- *Something blocks the way to the background service*: your sandbox does. Run the same
  command outside it, which the human has to allow. If they do not, stop and tell them.
- *Daily limit*: stop and tell the human, who can raise it.
- *Access expired*, or `kilit list` no longer shows the key as ready: request it again,
  with the command that `kilit list` shows, given the same `--env-file` as the run.
- *The human took the access away*: stop and tell them. Do not request it again on your own.
- *`kilit run` waits*: the human wants to allow every run that uses this key, or has to
  unlock the saved keys once after the computer started. Tell them.
  If they declined, do not start it again without checking with them.
- *A key is not selected in this run*: the code read an env file that names another
  key. Start it with the `--env-file` that fits, or stop it from reading that file.
- *401 or 403 from an approved host*: the saved key is wrong or lacks a permission.
  Do not debug the placeholder. Tell the human what the host answered, then ask
  for a new key with `kilit request NAME --replace`. The old key stays until they
  enter the new one. You cannot delete or change a key: do not run `kilit remove`.
- *The variable is empty in a one-line command*: your own shell expanded it too
  early. Use `kilit run -- sh -c 'curl -H "Authorization: Bearer $NAME" …'`.
