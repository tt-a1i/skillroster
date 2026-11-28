# SkillRoster v1.10.0 release receipt

CLI **1.10.0** bundles Bootstrap **1.8.54**. GitHub published four native
archives and four adjacent SHA-256 files on 2026-11-28 at 03:54:24 UTC.
[GitHub Release](https://github.com/tt-a1i/skillroster/releases/tag/v1.10.0)

## Source and validation

The annotated tag resolves to main merge commit `8863f1c55f7cf6b4d2065630abb984329df77625`.
[Candidate PR #406](https://github.com/tt-a1i/skillroster/pull/406)

- PR CI passed on Linux x86_64, Windows x86_64, and macOS arm64 and x86_64.
  [PR CI](https://github.com/tt-a1i/skillroster/actions/runs/46103109672)
- CI passed on the merged commit. [Main CI](https://github.com/tt-a1i/skillroster/actions/runs/46103832573)
- The formal tag run passed the Rust 1.85 repository gate, all four native
  builds, synthetic Plan/Apply/Undo, first use of the extracted archives, and
  Ubuntu WSL2 acceptance. The published files come from that run.
  [Release candidate](https://github.com/tt-a1i/skillroster/actions/runs/46103839245)

The first PR run exposed two portability assumptions in the test fixtures.
The tests now accept the wrapped `Next:` command and compare Windows paths
as paths.
[First PR CI](https://github.com/tt-a1i/skillroster/actions/runs/46102631222)

## Public archive hashes

| Target | Archive SHA-256 |
| --- | --- |
| aarch64-apple-darwin | `97811a78b64ce1ca062286606270c99dd9ec93c32783ff91bf43d0a1aa449251` |
| x86_64-apple-darwin | `b0ca035b2e2802b77ca1082be9fa295a012438678605a3792a79af5f31853c96` |
| x86_64-unknown-linux-gnu | `4aaad1d527f205a64cf62d9116f806084c45448584799d1a1ee3814ba57f42f8` |
| x86_64-pc-windows-msvc | `c894011d92acb9d82b25e79c2e4806a7fc0c3cf798a51647909c15e6e836288c` |

All eight files were downloaded from the public Release links and compared
byte-for-byte with the workflow artifacts. The four downloaded archives
matched their adjacent SHA-256 files. The public macOS arm64 binary passed
empty, small, duplicate, and large inventory first-use scenarios, including
Bootstrap setup, verification, and Undo in temporary homes.

## Homebrew tap and bottles

The SHA-guarded brew pr-pull workflow integrated Tap PR #26 at PR head
`86f6bc84f3b9e6cec2886911f4413a65c549677e`. Tap main is
`59d34d7d80e9fa9d9c4c3a4ba2f4f140b9a29142`. [Tap PR #26](https://github.com/tt-a1i/homebrew-skillroster/pull/26)

- The macOS and Linux jobs built, installed, and tested the bottles.
  [brew test-bot](https://github.com/tt-a1i/homebrew-skillroster/actions/runs/46105087995)
- The workflow published both bottles and updated the Tap Formula.
  [brew pr-pull](https://github.com/tt-a1i/homebrew-skillroster/actions/runs/46105570315)
- Both public downloads matched the Formula hashes. The public macOS arm64
  bottle also passed the four isolated first-use scenarios above.
  [Public bottles](https://github.com/tt-a1i/homebrew-skillroster/releases/tag/skillroster-1.10.0)

The tagged source archive has SHA-256
`21e906288b0646ccd9781ba2539ab6566869c5601654bda1e1541a97cdde8175`.

| Bottle | SHA-256 |
| --- | --- |
| arm64_tahoe | `7d31b1311f3997ef84011220ccd73b83f07bf6b8c6ebb519b2c0b8a9d8068afe` |
| x86_64_linux | `c1f8208e7377802cdf8a3271a6b2d44727362c21fb28237d85819bcfe34f4bde` |

## npm delivery

The npm registry still reports **1.9.1** as `latest` for the launcher and all
four platform packages. `npm whoami` returned `401 Unauthorized` and
v1.10.0 publication is pending maintainer `npm login`.
[Public npm package](https://www.npmjs.com/package/skillroster/v/1.9.1)

All five v1.10.0 packages were staged and packed offline from the verified
public archives. An offline macOS arm64 installation of the launcher and its
native optional dependency returned `skillroster 1.10.0` and passed `check`
in a temporary home and state directory.

After login, regenerate the packages from the same eight GitHub Release files.
Publish the four platform packages first and the launcher last.
[npm packaging and publication procedure](../../npm/README.md)
