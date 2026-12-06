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
      sha256 "075aa830042c004e61de49be0458a376da939a5d773c71b1c81ad96285b329b9"
    end

    on_intel do
      url "https://github.com/waterdolphinkiller/vaultrelay/releases/download/v#{version}/vaultrelay-x86_64-apple-darwin.tar.gz"
      sha256 "91153096889efda11e9267bfa2b57a6e4be679a5c6e8a69d9ea8689b7145da08"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/waterdolphinkiller/vaultrelay/releases/download/v#{version}/vaultrelay-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "9579b561143610eb30e2fe1f62c02d3ef0cafbf0faf8eee4c065cda4cb27637c"
    end

    on_intel do
      url "https://github.com/waterdolphinkiller/vaultrelay/releases/download/v#{version}/vaultrelay-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "5de22111c55979fd61c96aa2623130c0d79874319f57a865641b9760a309e2c9"
    end
  end

  def install
    bin.install "vaultrelay"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/vaultrelay --version")
  end
end
