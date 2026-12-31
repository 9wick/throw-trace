# リリース手順

[release-flow](https://github.com/9wick/release-flow) がリリース PR とバージョンを管理します。通常の開発は `main` に向けて行います。

| 操作 | 公開先 | バージョン例 |
| --- | --- | --- |
| `main` に push | npm の `beta` | `0.2.1-beta.0`, `0.2.1-beta.1` |
| `release` 宛ての PR をマージ | npm の `latest`、crates.io の3クレート、GitHub Releases の5環境向けバイナリ | `0.2.1` |

両方とも CI の成功後に公開します。公開するバージョンは Git タグとリリース PR から決まり、ビルド時にだけ Cargo と npm に反映されます。バージョン更新用のコミットは不要です。

## 正式版を出す

1. `main` への push で自動更新される `main` → `release` のドラフト PR を開きます。必要なら **Approve workflows to run** で CI を承認します。
2. タイトルを公開するバージョン（例 `0.3.0`、先頭の `v` は不要）にし、本文の `<!-- release-flow:notes -->` と `<!-- /release-flow:notes -->` の間にリリースノートを書きます。
3. **Ready for review** にし、CI と **Release version and notes** の成功を確認します。履歴を保つため **Create a merge commit** でマージします。`release` への直接 push では公開されません。
4. **Publish** で npm と crates.io への公開、GitHub Release の作成、公開済み npm パッケージの起動テストが成功したことを確認します。途中で失敗したら原因を解消して **Re-run failed jobs** を実行します。公開済みの同一バージョンはスキップします。

## 初回移行時の設定

この変更を `main` にマージする前に以下を設定します。

- 直近の正式版タグ `v0.2.0` のコミットから `release` ブランチを作成します。既定ブランチは `main` のままにします。
- [npm](https://docs.npmjs.com/trusted-publishers/) の `throw-trace` と [crates.io](https://crates.io/docs/trusted-publishing) の `throw-trace-core`、`throw-trace-ts`、`throw-trace` で Trusted Publisher を設定します。いずれも GitHub Actions、所有者 `9wick`、リポジトリ `throw-trace`、ワークフロー名 `publish.yml`、Environment は空欄です。旧設定の `release-plz.yml` は削除します。
- GitHub で **Allow GitHub Actions to create and approve pull requests** と **Allow merge commits** を有効にします。`release` は PR 必須にし、初回のチェック実行後に **Release version and notes** を必須チェックに追加します。
