# Win-CodexBar

[![VirusTotal: リリースはスキャン済み、レポートのリンクはリリースノートの末尾](https://img.shields.io/badge/VirusTotal-releases_scanned-3d3d44?labelColor=232326)](https://github.com/nesszer/Win-CodexBar/releases/latest)

[English](./README.md) | [简体中文](./README.zh-CN.md) | [繁體中文（臺灣）](./README.zh-TW.md) | [日本語](./README.ja-JP.md) | [한국어](./README.ko-KR.md) | [Español mexicano](./README.es-MX.md) | [Português (Brasil)](./README.pt-BR.md) | [Türkçe](./README.tr-TR.md)

Win-CodexBar は、複数の AI コーディングツールの使用量を Windows のシステムトレイから確認できるデスクトップアプリです。[CodexBar](https://github.com/steipete/CodexBar) の考え方を、Tauri + React のデスクトップシェルと共有 Rust バックエンドで Windows 向けに移植しています。

<table>
  <tr>
    <td width="36%" align="center">
      <img src="docs/images/tray-panel.png" alt="プロバイダー使用量カードを表示する Win-CodexBar のトレイパネル"/>
    </td>
    <td width="64%" align="center">
      <img src="docs/images/settings-providers.png" alt="Win-CodexBar のプロバイダー設定画面"/>
    </td>
  </tr>
</table>

## 主な機能

- **56 プロバイダー**: Codex、Claude、Copilot、OpenRouter、Cursor、Gemini、DeepSeek、MiniMax、Kiro、Antigravity、Groq、Qoder、Sakana AI、CrossModel など。
- **トレイ中心のワークフロー**: コンパクトなプロバイダー一覧、使用量カード、更新、設定、終了操作。
- **プロバイダー設定**: ソース選択、認証情報、Cookie インポート、トークンアカウント、API キー、リージョン、トレイ表示設定。
- **Windows 認証情報保護**: アプリ管理の API キー、手動 Cookie、トークンアカウントを、利用可能な場合はユーザー単位の DPAPI で保護。
- **ブラウザー Cookie インポート**: Chrome、Edge、Brave、Firefox に対応。プロバイダーごとに明示的に有効化します。
- **ローカル CLI**: 使用量、コスト、設定、診断、ローカル連携をスクリプトから利用できます。
- **インストーラー / ポータブルビルド**: WebView2 Runtime、VC++ Runtime、SHA-256 チェックサムを含みます。

> [!WARNING]
> **Windows Defender や SmartScreen が Win-CodexBar を警告またはブロックすることがあります。** リリースはまだコード署名されていません。SignPath Foundation はプロジェクトを承認済みで、Release 証明書の発行後に署名が有効になります。また、ブラウザーの Cookie インポート機能（マルウェアと同じく Windows DPAPI で Cookie を読み取る）により、`Trojan:Win32/Wacatac.B!ml` のような機械学習ベースの検出が出ることがあります。これらは誤検知です。実行する前に、ダウンロードしたフォルダーで、ダウンロードしたファイルに対して `Get-FileHash` (PowerShell; cmd: `certutil -hashfile <file> SHA256`) を実行し（例: `Get-FileHash .\CodexBar-0.88.4-Setup.exe`）、対応する `.sha256` ファイルのハッシュと比較してください。一致しない場合はファイルを削除してください。一致した場合にのみ、「Windows によって PC が保護されました」と表示されたら、**詳細情報**、**実行** の順にクリックしてください。新しいリリースは公開後に VirusTotal でスキャンされ、スキャンが完了するとリンクがリリースノートの末尾に追加されます。最新情報と報告: [#1356](https://github.com/nesszer/Win-CodexBar/issues/1356)。

> [!IMPORTANT]
> 公式のダウンロード元は [GitHub Releases](https://github.com/nesszer/Win-CodexBar/releases) と `winget install Finesssee.Win-CodexBar` のみです。他のサイトから CodexBar をインストールしたり、誰かが「修正」として投稿したコマンドを貼り付けたりしないでください。公式サイトは [wcb.nesszerra.xyz](https://wcb.nesszerra.xyz) です。サイト自体ではファイルを配布せず、上記 2 つの入手先だけを案内しています。

## インストール

Windows Package Manager でインストールできます。

```powershell
winget install Finesssee.Win-CodexBar
```

または [GitHub Releases](https://github.com/Finesssee/Win-CodexBar/releases) から最新のインストーラー / ポータブル版をダウンロードしてください。

- インストーラー: `CodexBar-<version>-Setup.exe`
- ポータブル: `CodexBar-<version>-portable.exe`
- チェックサム: 各リリースに `.sha256` ファイルが含まれます

## 初回起動

1. スタートメニューまたはポータブル exe から **CodexBar** を起動します。
2. トレイアイコンをクリックして使用量パネルを開きます。
3. **Settings -> Providers** を開きます。
4. 使うプロバイダーを有効化します。
5. OAuth / デバイスログイン、API キー、ブラウザー Cookie、ローカル CLI ログイン、トークンアカウントなど、必要な認証情報を追加します。

Claude では、Claude の設定ページと同じ使用量に近づけるため、ブラウザー Cookie / sessionKey が優先です。OAuth と CLI はフォールバックとして利用できます。Codex や Gemini など CLI ベースのプロバイダーは、先に各プロバイダーの CLI でログインしてください。

## 最新リリース

現在の変更履歴は [CHANGELOG.md](CHANGELOG.md) を参照してください。対応プロバイダーの一覧は [English README](./README.md#supported-providers) にあります。

## ソースからビルド

```powershell
# 前提: Node.js + pnpm。Rust と MinGW は必要に応じてスクリプトがインストールします。
git clone https://github.com/Finesssee/Win-CodexBar.git
cd Win-CodexBar
.\scripts\dev.ps1
```

便利な開発フラグ:

```powershell
.\scripts\dev.ps1 -Release      # 最適化ビルド
.\scripts\dev.ps1 -SkipBuild    # 直前のビルドを再起動
```

CLI 例:

```bash
codexbar-cli --help
codexbar-cli diagnose --pretty
codexbar-cli usage -p claude
codexbar-cli usage -p all
codexbar-cli cost -p codex
```

## プライバシー

- **基本はローカル**: プロバイダーデータは既知のローカルパス、または設定したプロバイダー API から読み取ります。
- **Cookie は任意**: ブラウザー Cookie 抽出は、有効化したプロバイダーに対してのみ実行されます。
- **シークレット保護**: API キー、手動 Cookie、トークンアカウントはセキュアファイル層で保存され、Windows では利用可能な場合 DPAPI を使います。
- **安全な診断**: 診断はプロバイダー、ソース、状態のメタデータのみを表示し、Cookie、API キー、Bearer トークン、OAuth 値は表示しません。

## ドキュメント

| トピック | リンク |
|---|---|
| ソースからビルド | [docs/BUILDING.md](docs/BUILDING.md) |
| WSL セットアップと認証 Tips | [docs/WSL.md](docs/WSL.md) |
| ブラウザー Cookie の詳細 | [docs/COOKIES.md](docs/COOKIES.md) |

## クレジット

- 元の macOS アプリ: Peter Steinberger 氏の [steipete/CodexBar](https://github.com/steipete/CodexBar)
- コスト追跡は [ccusage](https://github.com/ryoppippi/ccusage) から着想を得ています

## ライセンス

元の CodexBar と同じ MIT ライセンスです。
