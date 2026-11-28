module.exports = {
  branches: ["main"],
  plugins: [
    "@semantic-release/commit-analyzer",
    "@semantic-release/release-notes-generator",
    "@semantic-release/changelog",
    [
      "@semantic-release/exec",
      {
        // Bump the version in Cargo.toml so `cargo build`/`cargo deb`
        // produce artifacts with the new version.
        prepareCmd:
          "sed -i 's/^version = \".*\"/version = \"${nextRelease.version}\"/' Cargo.toml",
      },
    ],
    [
      "@semantic-release/git",
      {
        assets: ["Cargo.toml", "CHANGELOG.md"],
        message:
          "chore(release): ${nextRelease.version} [skip ci]\n\n${nextRelease.notes}",
      },
    ],
    "@semantic-release/github",
  ],
};
