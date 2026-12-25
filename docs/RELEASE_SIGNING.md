# Signing releases

Every release carries `Snaptern-<version>-SHA256SUMS.txt` and its signature, `Snaptern-<version>-SHA256SUMS.txt.minisig`.
The updater refuses a release whose signature is missing, wrong or made with another key.
The signature is made with [minisign](https://jedisct1.github.io/minisign/) by the `publish` job in `.github/workflows/release.yml`.

- **Public key:** `crates/app/update-key.pub`, built into the app. Release builds fail while it holds no key.
- **Secret key and password:** only with you and in the GitHub environment `release-signing`. Never in the repository.

## Set it up (once, before the first signed release)

1. Install minisign (`brew install minisign`).
2. Create the key outside the repository. Choose a long, random password from your password manager.

   ```bash
   mkdir -p ~/snaptern-signing && cd ~/snaptern-signing
   minisign -G -E -p minisign.pub -s snaptern-update.key
   ```

3. Keep `snaptern-update.key` in two places that don't depend on this computer or on GitHub, for example a password manager and an encrypted USB stick.
   Store the password apart from the key file.
4. In the repository on GitHub, open **Settings > Environments** and create `release-signing`.
   Add yourself as a required reviewer, so that nothing is signed until you approve it.
   Under **Deployment branches and tags**, allow only the tags `v*` and the branches you make draft releases from.
5. Add two secrets to that environment (not to the repository, where every workflow could read them):

   ```bash
   gh secret set UPDATE_SIGNING_KEY --env release-signing < snaptern-update.key
   gh secret set UPDATE_SIGNING_PASSWORD --env release-signing
   ```

   Run them in a checkout of the repository or add `-R magusoft-corp/snaptern`. The second one asks for the password.
6. Replace the content of `crates/app/update-key.pub` with the content of `minisign.pub` and commit it.
7. Make a draft release first. Its files must include the `.minisig`, and this must print "Signature and comment signature verified":

   ```bash
   minisign -V -p crates/app/update-key.pub -m Snaptern-<version>-SHA256SUMS.txt
   ```

8. Delete the key file from this computer once both copies are safe.

## The first signed release

Versions 0.6.0 to 0.15.0 don't know about signatures. They ignore the extra file and update to the first signed release as before, so nobody is stranded.
That one update is still protected only by HTTPS and the checksums. From then on, the installed app checks the signature of every update.

**Every later release must be signed with the same key.** An unsigned one is refused by every installation that has the key.
Don't delete the `.minisig` from a release and don't edit its checksum list by hand.

## Change the key

1. Create the new key as above and put its public key into `crates/app/update-key.pub`.
2. The next release must contain the new public key and still be signed with the **old** secret key.
   The "Sign checksums" step checks the signature against `crates/app/update-key.pub`. For this one release, commit the old public key as a second file and pass its path to `scripts/sign-checksums.sh` as the second argument.
3. Put the new secret key into the environment and sign every release after that with it.

The updater only ever fetches the latest release. An installation that skips the release from step 2 refuses the later ones and has to be updated by hand, so leave that release as the latest for as long as you can.

## If the key or its password is lost

Installed versions can't be told to trust a new key, so they refuse every later update and keep working as they are.
Create a new key, publish a release with it, and tell people to download that version from the website once. Updates work again from there.

## If the key leaks

Someone with the key still needs to get a file onto the GitHub release (or a repository account) to use it.
Remove the secrets from GitHub, check the published releases, and change the key as above right away.
