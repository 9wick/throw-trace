# throw-trace

[![Crates.io](https://img.shields.io/crates/v/throw-trace)](https://crates.io/crates/throw-trace)
[![npm](https://img.shields.io/npm/v/throw-trace)](https://www.npmjs.com/package/throw-trace)

TypeScriptの`@throws` TSDoc宣言の漏れを検出する静的解析ツール。

関数が投げる可能性のある例外を追跡し、`@throws`が正しく宣言されているかをチェックします。

宣言を必須にする対象は、関数宣言・変数に束縛した関数・クラスメソッドなどの名前付き関数です。
匿名コールバックは独立して例外伝播を解析しますが、単独の宣言は必須にせず、`fix` でも追加しません。
返却するだけのコールバックの例外は、ファクトリへ伝播しません。IIFEや引数として渡した
コールバックは呼び出し経路へ伝播します。引数コールバックの実行時期は現状では保守的に扱います。

## インストール

```bash
# npm
npx throw-trace --help

# beta（main）
npx throw-trace@beta --help

# cargo
cargo install throw-trace
```

## 使い方

### 基本

```bash
# カレントディレクトリをチェック
throw-trace check

# 特定のファイルやディレクトリを指定
throw-trace check src/
throw-trace check src/service.ts
```

### 解析キャッシュ

`check` と `fix` は、実行ディレクトリを基準にした相対パスで `.throw-trace/cache.json` に解析結果を保存します。
tsserver が利用できる環境では、TypeScript のモジュール解決を使って import、再エクスポート、型宣言の依存先をたどります。
直近の解析対象、読み込んだファイルのハッシュ、解決候補の有無、ディレクトリの一覧、リンクの解決先を保存します。
これらの入力が一致すると、前回の `check` の診断と LSP 違反、または修正が不要だった `fix` の結果を Node.js や tsserver を起動せずに再利用します。
`--exclude` で診断対象から外したファイルも、型の判定に参照された場合は入力に含まれます。
入力が変わると、ファイルごとに前回の解決条件を照合し、条件が変わったファイルの依存先を再計算します。
解決結果や内容が変わったファイルから参照元をたどり、影響する範囲のハッシュを更新します。
たとえば、どこからも参照されていない除外テストの名前だけを変えた場合、Node.js で型宣言への影響を確認し、解析対象の依存関係が同じなら tsserver を起動せずに結果を再利用します。
グローバル宣言やモジュール拡張を含むファイルはプロジェクト全体に影響し得るため、ファイル全体を依存先に含めます。

定義解決と型チェックはファイルごとに依存先を検証し、診断は関数の呼び出し関係と実際に参照した型情報を検証します。
tsserver がない場合は従来のワークスペース全体の設定を使います。依存グラフの生成に失敗した場合は警告を出し、ファイル単位の構文解析結果だけを再利用します。

別の worktree で再利用するには、両方のプロジェクトルートから実行し、同じ位置にキャッシュをコピーします。
実行ディレクトリ外のファイルも解析できますが、外部パスを含む結果は保存しません。

### オプション

```bash
# 除外パターンを指定
throw-trace check src/ --exclude "**/*.test.ts"

# JSON形式で出力
throw-trace check src/ --format json
```

### 同期（fix）

解析したthrow契約に合わせて、`@throws`宣言を同期します。
不足する宣言を追加し、型だけ、または`from`句付きの機械管理可能な宣言がstaleなら削除します。
説明文付きの手書き宣言は、解析対象外のthrow情報を失わないよう保持します。

```bash
# カレントディレクトリを修正
throw-trace fix

# 特定のファイルやディレクトリを指定
throw-trace fix src/

# 除外パターンを指定
throw-trace fix src/ --exclude "**/*.test.ts"
```

挿入される宣言には伝播元の情報が含まれます：

```typescript
/**
 * @throws {ValidationError} from validator.ts:validate
 */
function createUser(name: string) {
  validate(name);
}
```

### Exit code

| code | 意味 |
|------|------|
| 0 | 違反なし |
| 1 | `@throws`宣言の漏れを検出 |
| 2 | 実行時エラー（存在しないパス、不正なオプションなど） |

## 検出例

以下のコードでは、`createUser`関数が`validate`を呼び出していますが、`@throws`が宣言されていません。

```typescript
/**
 * @throws {ValidationError} 入力が不正な場合
 */
function validate(input: string) {
  if (!input) {
    throw new ValidationError("Input required");
  }
}

// @throws宣言が漏れている
function createUser(name: string) {
  validate(name);  // ValidationErrorが伝播する可能性
  // ...
}
```

throw-traceはこれを検出し、以下のように報告します：

```
error: missing @throws declaration
  --> src/service.ts:createUser
   |
   | ValidationError propagates from src/validator.ts
   |
   = help: add @throws {ValidationError} to function createUser
```

## 対応パターン

### throw検出

```typescript
throw new ValidationError("msg");     // Named型として検出
throw new Error("msg");               // Named型として検出
throw "error";                        // Unknown型
```

### Unknown型の扱い

throw式から型名を静的に特定できない場合、その throw は `Unknown` として扱われます。
tsserverが利用可能なら throw 元のソース位置で型解決を試み、解決できた型名（例: `Error`）で照合します。

型解決できなかった `Unknown` は、`@throws {unknown}` で宣言すると満たせます：

```typescript
/**
 * @throws {unknown}
 */
function rethrow(e: unknown) {
  throw e;
}
```

`throw-trace fix` が生成する `@throws {unknown} from <file>:<func>` の `from` 句は伝播元を示す補足情報で、照合には型名のみが使われます（`from` 句なしでも満たせます）。

### try-catch捕捉

```typescript
function safe() {
  try {
    riskyOperation();
  } catch (e) {
    if (e instanceof ValidationError) {
      return null;  // ValidationErrorは捕捉済み → @throws不要
    }
    throw e;        // その他はre-throw → @throws必要
  }
}
```

### 伝播追跡

呼び出し先の関数が投げる例外は、呼び出し元にも伝播します。throw-traceはcall graphを構築し、再帰的に追跡します。

## 出力形式

### text（デフォルト）

```
error: missing @throws declaration
  --> src/service.ts:createUser
   |
   | ValidationError propagates from Span { start: 50, end: 80 }
   |
   = help: add @throws {ValidationError} to function createUser

Found 3 errors in 2 files
```

### json

```json
{
  "diagnostics": [
    {
      "file": "src/service.ts",
      "function": "createUser",
      "missing_throws": [
        {
          "error_type": "ValidationError",
          "origin_file": "",
          "origin_line": 50
        }
      ]
    }
  ],
  "summary": {
    "errors": 3,
    "files_checked": 10
  }
}
```

## 外部ライブラリについて

外部ライブラリ（npm packages、Node.js標準ライブラリ）の関数呼び出しは追跡対象外です。外部ライブラリを呼び出す境界となる関数には、手動で`@throws`を記述してください。

## リリース

`main` へのマージで npm の `beta` 版を公開します。正式版は [リリース手順](docs/release.md) に従って `main` から `release` への PR をマージすると公開されます。

## ライセンス

MIT License - see [LICENSE](LICENSE) for details
