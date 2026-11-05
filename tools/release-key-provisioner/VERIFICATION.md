# Offline provisioner verification — 2026-10-22

## Native Windows follow-up

- Actual runtime: Python 3.14.3 and cryptography 46.0.5. This differs from `requirements-operator.txt`'s 50.0.0 pin; no dependency was installed or upgraded during these checks. The previous Linux dependency result is recorded separately below.
- Initial run: twenty unittest cases, **16 passed, 4 skipped**. The skipped cases were three existing POSIX/symlink conditions and the optional Rust bridge, which was not yet configured. No failed native case was converted to a skip.
- Follow-up after the debug Rust bridge was built and `TUF_ROOT_PROBE` configured: twenty cases, **17 passed, 3 skipped**, with the bridge's eleven acceptance/rejection scenarios also passing. The remaining skips are the same POSIX/symlink conditions. The coordinating agent reviewed the actual command stdout in session `20648`; the JSON evidence record preserves the initial result and appends this follow-up, without claiming that a complete stdout log was saved.
- Six ephemeral encrypted Ed25519 PKCS#8 files were persisted and decrypted/read back against their public keys, with wrong-password rejection, 2-of-3 root policy, public-only output, recovery readback, and test-marker rejection by the production path.
- Native `MoveFileExW` no-clobber publication preserved an existing final file. Simulated second-private-file failure left no public root or completion marker and prevented reuse of that partial vault.
- Native read-only ownership/DACL checks passed on a private directory and an individual private file, with SDDL readback unchanged before and after. A deliberately broad `Everyone` ACE applied **only at creation of a new empty test directory** was rejected; both that object's SDDL and its existing parent's SDDL stayed unchanged. No existing ACL, production parent directory, or user security policy was changed.
- Root cause of the original three Windows errors: CPython's private `mkdir(0o700)` creates OWNER RIGHTS (`S-1-3-4`) plus SYSTEM/Administrators grants. Windows defines OWNER RIGHTS as the current object owner. The audit had already verified `owner == current user` but then misclassified this owner alias as another principal. The fix recognizes that equivalent owner ACE after the ownership check; Everyone/Authenticated Users, foreign owners, unfamiliar principals, and a non-inherit-only Creator Owner grant remain refused.
- All ephemeral vaults and ACL fixture directories were under `F:\CodexData\gloamere-image\finish-20261022\build\tmp` and were removed by the test harness. No production root or production key was generated, no existing private vault was read, and no password was requested from a user or saved.
- Public-bundle origin is now exactly `https://image.gloamere.cn`; this does not activate production trust or verify the site's HTTPS.
- The native bridge accepted the valid Python-generated root and signed repository, and rejected below-threshold signatures, corrupted signatures, root-body tampering, wrong bundle origin, wrong root length, a private bundle field, an expired root, a future-issued root, a signed private-key field, and a shared role key. This uses ephemeral test material and the existing debug-only fixture transport, not production keys or a live update server.

Evidence for the OWNER RIGHTS interpretation is the [Microsoft well-known SID table](https://learn.microsoft.com/en-us/windows-server/identity/ad-ds/manage/understand-security-identifiers), and CPython's [Windows private mkdir implementation](https://github.com/python/cpython/blob/v3.14.4/Modules/posixmodule.c#L5370-L5378). The latter uses the protected `OW` ACE when creating a new directory; recognizing its semantics does not add access for another user and does not modify an ACL.

## Historical Linux checks — 2026-10-10

- Python 3.12, cryptography 50.0.0: 17 unittest cases, no skips with the Rust bridge configured.
- Rust 1.96.0: standalone debug bridge build, `cargo clippy -- -D warnings`, and `cargo fmt --check`.
- Encryption/decryption round trip of six ephemeral Ed25519 PKCS#8 private keys, wrong-password rejection, public-only output, and read-only recovery verification.
- Default dry run creates no files and never calls key generation; arbitrary production destination is refused before key generation.
- Redirected password input and getpass echo fallback are refused; no password command-line option exists.
- Existing empty/nonempty destinations, traversal, symlink ancestors, unsafe POSIX parent permissions, non-profile canonical input, and no-clobber writes are rejected.
- Simulated second-private-file write failure leaves no public root or completion marker and blocks reuse of the partial destination.
- Recovery rejects a private file changed to mode 0644; a mocked Windows DACL test rejects an Everyone grant on an individual encrypted private file. This mocked case is not native Windows verification.
- Eleven Rust bridge scenarios: valid Python-generated root and signed repository accepted; below-threshold signatures, corrupted signatures, root-body tampering, wrong bundle origin, wrong root length, private bundle field, expired root, future-issued root, signed private key field, and shared role key all rejected.

The bridge calls the public fresh-provisioning constructor `ProductionConfig::from_reviewed_public_bundle` and then `fixture::verify_fixture_repository`. It intentionally does not call the private historical compiled-anchor constructor. The core's separate historical-anchor path can allow an expired embedded root to reach authenticated sequential rotation without weakening this helper's fresh-root gate. The public constructor/schema contract is unchanged by that lifecycle split.

## Not established

- No production key was generated or imported, no user passphrase was received, and no live trust bundle was embedded.
- These provisioner checks did not change server, TLS, certificate, port, SSH, scheduler, online signing service, or existing security permissions. Other repository deployment work is documented separately.
- Native Windows DACL, `MoveFileExW`, and the configured Rust bridge checks are covered above. Native Python 3.11, the pinned cryptography 50.0.0 Windows environment, junction/reparse race tests, removable-media behavior, real hidden-terminal input, and power-loss durability are not established by these runs and remain separate acceptance work.
- No independent offline backup of production keys exists. Creation approval, a trusted user-local hidden prompt, separate custody, and an independent recovery drill remain prerequisites.
- This is not a completed publishing/refresh service, and the helper is not an application runtime dependency.

All test private material was generated only in memory or labelled temporary directories and removed by the test harness. No private key fixtures are part of the source deliverable. Python caches and Rust target outputs are excluded.
