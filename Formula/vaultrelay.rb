# Homebrew Formula for VaultRelay
#
# Installation:
#   brew tap waterdolphinkiller/vaultrelay https://github.com/waterdolphinkiller/vaultrelay
#   brew install waterdolphinkiller/vaultrelay/vaultrelay
#
# Release maintenance:
#   After cutting a new GitHub Release tag (e.g. v0.1.0), update `version` below
#   and replace each `sha256` value with the matching digest from `SHA256SUMS.txt`
#   published at https://github.com/waterdolphinkiller/vaultrelay/releases/latest.

class Vaultrelay < Formula
  desc "Single-binary Rust CLI, stdio MCP server, and Agent Hooks tool for sharing an Obsidian Markdown vault across AI agents"
  homepage "https://github.com/waterdolphinkiller/vaultrelay"
  version "0.1.0"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    on_arm do
      url "https://github.com/waterdolphinkiller/vaultrelay/releases/download/v#{version}/vaultrelay-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_SHA256_FROM_RELEASE_SHA256SUMS_AARCH64_APPLE_DARWIN"
    end

    on_intel do
      url "https://github.com/waterdolphinkiller/vaultrelay/releases/download/v#{version}/vaultrelay-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_SHA256_FROM_RELEASE_SHA256SUMS_X86_64_APPLE_DARWIN"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/waterdolphinkiller/vaultrelay/releases/download/v#{version}/vaultrelay-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_SHA256_FROM_RELEASE_SHA256SUMS_AARCH64_LINUX_GNU"
    end

    on_intel do
      url "https://github.com/waterdolphinkiller/vaultrelay/releases/download/v#{version}/vaultrelay-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_SHA256_FROM_RELEASE_SHA256SUMS_X86_64_LINUX_GNU"
    end
  end

  def install
    bin.install "vaultrelay"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/vaultrelay --version")
  end
end
