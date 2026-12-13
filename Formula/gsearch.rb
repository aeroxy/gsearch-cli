class Gsearch < Formula
  desc "Standalone Google Search CLI powered by Gemini API"
  homepage "https://github.com/aeroxy/gsearch-cli"
  url "https://github.com/aeroxy/gsearch-cli/releases/download/0.2.2/gsearch_macos_arm64.zip"
  sha256 "c8761148ca2549cc73aa3726890a8aee63adf8c28341f77184ec76d581f45389"
  license "MIT"

  def install
    bin.install "gsearch"
  end

  test do
    assert_match "gsearch #{version}", shell_output("#{bin}/gsearch --version")
  end
end
