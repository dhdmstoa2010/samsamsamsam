# GitHub PR Reviewer

Rust 웹훅 서버가 GitHub PR의 변경 사항을 가져오고, OpenAI Responses API 또는 Gemini API로 요약과 파일별 지적 사항을 생성해 PR 대화 탭에 댓글 하나로 게시합니다. GitHub App 모드에서는 앱 이름의 봇 계정이 댓글을 게시합니다.

## GitHub에서 설치하고 사용하기

1. [GitHub에서 앱 설치](https://github.com/apps/codesamsamsami/installations/new)를 열고 개인 계정이나 조직을 선택합니다.
2. **Only select repositories**를 선택하고 리뷰를 받을 저장소를 지정합니다.
3. 첫 PR 이벤트가 서버에 도착하면 봇 운영자에게 사용 승인 요청이 등록됩니다. 운영자가 승인하면 이후 PR 이벤트부터 자동 리뷰가 시작됩니다.
4. PR의 **Conversation** 탭에서 아래 예시처럼 새 댓글을 작성하면 봇이 같은 PR에 답합니다. 봇의 인라인 리뷰에는 해당 스레드에서 바로 답글을 달아도 됩니다. 자동 인라인 리뷰를 다시 실행하려면 PR 대화 탭에 `@codesamsamsami 리뷰해줘`를 새 댓글로 작성합니다.

```text
@codesamsamsami 이 PR의 핵심 변경을 두 문장으로 요약해줘.
```

PR 댓글 호출은 저장소 소유자, 조직 멤버 또는 협업자의 댓글에 응답합니다. 승인된 저장소의 PR 변경 내용과 리뷰에 필요한 일부 파일 내용은 운영자가 설정한 AI 모델로 전달됩니다. 일반 설치는 다운로드와 개인 API 키 입력 없이 이용할 수 있습니다.

### 기존 설치에서 댓글 호출 권한 승인

PR 일반 댓글을 받으려면 설치에 **Issues 읽기 전용** 권한이 있어야 합니다.

- 개인 계정은 **Settings → Applications → Installed GitHub Apps → codesamsamsami → Configure**로 이동합니다.
- 조직은 조직 소유자가 **조직 Settings → Third-party Access → GitHub Apps → codesamsamsami → Configure**로 이동합니다.
- **Review request → Accept new permissions**를 누른 뒤 PR에 새 멘션 댓글을 작성합니다. [GitHub 앱 설치 관리 안내](https://docs.github.com/en/apps/using-github-apps/reviewing-and-modifying-installed-github-apps)

[설치 안내 페이지](https://samsamsam678.github.io/samsamsamsam/)에서 일반 설치와 자체 서버 운영용 테스트 빌드를 확인할 수 있습니다.

## GitHub App으로 실행

1. 개인 또는 조직 계정에서 [GitHub App을 등록](https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/registering-a-github-app)합니다. 운영 서버의 공개 HTTPS 주소에 `/webhook`을 붙여 Webhook URL로 설정합니다. Repository permissions에서 **Pull requests → Read and write**를 지정하고 **Pull request** 이벤트를 구독합니다.
2. 앱 설정에서 RSA 비밀 키를 생성하고, 파일을 서버에만 보관합니다. `.env.example`을 `.env`로 복사하고 아래 값을 입력합니다.

   | 환경변수 | 설정 |
   | --- | --- |
   | `GITHUB_AUTH_MODE` | `app` |
   | `GITHUB_APP_CLIENT_ID` | GitHub App 설정의 Client ID. 숫자 App ID는 `GITHUB_APP_ID`로 대신 설정할 수 있습니다. |
   | `GITHUB_APP_PRIVATE_KEY_PATH` | 서버에 저장한 RSA PEM 파일의 경로. |
   | `GITHUB_WEBHOOK_SECRET` | GitHub App 웹훅의 Secret과 같은 값. |
   | `OPENAI_API_KEY` | 서버의 OpenAI 프로젝트 키. |

3. `cargo run --locked`로 서버를 실행한 뒤, 대상 저장소에 앱을 [설치](https://docs.github.com/en/apps/using-github-apps/installing-your-own-github-app)합니다. 로컬 테스트에서는 ngrok 같은 HTTPS 터널의 주소를 사용합니다.
4. 텍스트 변경이 있는 PR을 열고 봇 작성자로 댓글이 표시되는지 확인합니다. 서버는 웹훅의 설치 ID로 GitHub에 토큰을 요청하고, 토큰을 해당 저장소와 PR 권한으로 한정합니다.

앱 설치용 토큰 흐름은 [GitHub 문서](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-an-installation-access-token-for-a-github-app)를 참고하세요. `.env`와 PEM 파일은 Git 저장소나 설치 ZIP에 포함하지 않습니다.

## PAT로 로컬 테스트

1. 기존 macOS 다운로드 ZIP을 받아 풀거나 소스 저장소를 클론합니다.
2. [Rust와 Cargo](https://www.rust-lang.org/tools/install)를 설치합니다. 로컬에서 GitHub 이벤트를 받으려면 [ngrok](https://ngrok.com/docs/start)도 설치하고 본인 계정으로 인증합니다.
3. 각자 테스트 저장소용 PAT와 OpenAI API 키를 발급하고, 아래 단계에 따라 본인의 `.env`를 만듭니다. 저장소 웹훅 설정에는 해당 저장소의 관리자 권한이 필요합니다.
4. 프로젝트 폴더에서 `cargo run --locked`를 실행하고 저장소의 웹훅을 연결합니다. 실행 파일을 Cargo로 설치하려면 `cargo install --path . --locked`를 실행한 뒤, `.env`가 있는 폴더에서 `github-pr-reviewer`를 실행합니다.

서버는 실행되면 기본적으로 `127.0.0.1:3000/webhook`에서 GitHub 이벤트를 기다립니다. 서명이 맞는 PR 열기 또는 새 커밋 이벤트가 오면 diff를 조회하고 OpenAI API를 호출한 뒤 PAT 소유자 이름으로 댓글을 게시합니다. 로컬 테스트에서는 서버와 터널을 켜 둔 동안 이벤트를 처리합니다. 상시 운영은 공개 HTTPS 주소와 계속 실행되는 서버가 필요합니다.

### 1. 로컬 설정

Rust stable(2024 에디션 지원)과 Cargo가 필요합니다. 설치가 필요하면 [Rust 설치 안내](https://www.rust-lang.org/tools/install)를 참고하세요.

```sh
cp -n .env.example .env
chmod 600 .env
openssl rand -hex 32
```

생성한 값을 `.env`의 `GITHUB_WEBHOOK_SECRET`에 넣습니다. GitHub 웹훅의 Secret에도 같은 값을 입력합니다.
소스 저장소의 설정 예제를 사용하는 경우 `GITHUB_AUTH_MODE=pat`로 변경하고 `GITHUB_TOKEN`을 설정합니다.

| 환경변수 | 설정 |
| --- | --- |
| `GITHUB_WEBHOOK_SECRET` | GitHub와 공유하는 웹훅 서명 비밀값입니다. |
| `GITHUB_TOKEN` | 테스트할 저장소에 한정된 fine-grained PAT입니다. 해당 저장소의 **Pull requests → Read and write** 권한이 필요합니다. |
| `LLM_PROVIDER` | `openai`(기본) 또는 `gemini`. |
| `OPENAI_API_KEY` | `LLM_PROVIDER=openai`일 때 필요한 OpenAI API 프로젝트 키입니다. |
| `GEMINI_API_KEY` | `LLM_PROVIDER=gemini`일 때 필요한 Google AI Studio API 키입니다. |
| `GEMINI_MODEL` | 기본값은 `gemini-3.5-flash`입니다. JSON 스키마 출력을 지원하는 다른 Gemini 모델로 바꿀 수 있습니다. |
| `OPENAI_MODEL` | 기본값은 `gpt-6.2-sol`입니다. 다른 Responses API Structured Outputs 지원 모델로 바꿀 수 있습니다. |
| `REVIEW_STYLE` | 기본 말투는 한국어 하이텐션이며 PR 작성자를 ‘대장’이라고 부릅니다. 값에 공백이 있으면 따옴표로 감쌉니다. |
| `BIND_ADDR` | 기본값은 `127.0.0.1:3000`입니다. |
| `RUST_LOG` | 기본 로그 레벨은 `info`입니다. |

`.env`는 Git에서 제외됩니다. PR의 일부 diff가 리뷰 요청에 포함되므로, OpenAI API로 검토할 수 있는 저장소로 테스트하세요. 서버는 Responses API 요청에 `store: false`를 설정합니다. [GitHub 댓글 API 권한](https://docs.github.com/en/rest/issues/comments#create-an-issue-comment) · [OpenAI Structured Outputs](https://developers.openai.com/api/docs/guides/structured-outputs)

```sh
cargo test --locked
cargo run --locked
```

테스트는 실제 API 키 없이 실행됩니다. GitHub의 공식 HMAC 테스트 벡터, 이벤트 필터링, diff 제한, 모의 GitHub/OpenAI 서버를 통한 앱 JWT 서명과 설치 토큰 기반 댓글 게시를 검증합니다.

### 2. 저장소 웹훅으로 테스트

1. 서버를 켠 상태에서 [ngrok](https://ngrok.com/docs/getting-started/)을 별도 터미널에서 실행합니다. `BIND_ADDR` 포트를 바꿨다면 같은 포트를 지정합니다.

   ```sh
   ngrok http 3000
   ```

2. GitHub 테스트 저장소에서 **Settings → Webhooks → Add webhook**을 엽니다. **Payload URL**에 ngrok이 발급한 HTTPS 주소와 `/webhook`을 입력합니다. **Content type**은 `application/json`으로 선택하고 **Secret**에 `GITHUB_WEBHOOK_SECRET` 값을 입력합니다.
3. **Let me select individual events**에서 **Pull requests**를 선택한 뒤 활성화합니다. **Recent Deliveries**에서 초기 `ping` 응답이 `200`인지 확인합니다.
4. 작은 텍스트 변경이 포함된 PR을 새로 열거나 PR 브랜치에 커밋을 푸시합니다. GitHub 배송 기록의 `202`, 서버의 `review comment posted` 로그, PR 대화 탭의 **자동 코드 리뷰** 댓글을 확인합니다. [GitHub 웹훅 테스트 안내](https://docs.github.com/en/webhooks/testing-and-troubleshooting-webhooks/testing-webhooks)

`401`이면 GitHub 웹훅 Secret과 `.env` 값을 비교하세요. `202` 이후 댓글이 없으면 서버 로그에서 GitHub PAT 권한, OpenAI 키와 모델 접근 권한, 검토 중 PR이 갱신되거나 닫혔는지 확인하세요. 일시적인 오류를 해결한 뒤 **Recent Deliveries → Redeliver**로 다시 시도할 수 있습니다.

### Gemini 사용 시 주의

Gemini를 쓰려면 `.env`에 `LLM_PROVIDER=gemini`와 `GEMINI_API_KEY`를 넣습니다. 키는 [Google AI Studio](https://aistudio.google.com/apikey)에서 발급합니다. **무료 등급으로 보낸 요청은 Google이 제품 개선에 사용할 수 있다고 안내합니다.** PR diff와 파일 내용이 모델로 전달되므로, 비공개 저장소나 남의 저장소를 리뷰하려면 결제를 연결한 유료 등급(Cloud Billing 연결 프로젝트)의 키를 쓰세요. OpenAI 경로의 `store: false`에 해당하는 설정은 Gemini 호출에 없습니다.

## 3. 처리 흐름

1. `config.rs`가 실행에 필요한 설정을 읽고 `main.rs`가 HTTP 클라이언트와 axum 라우터를 연결합니다.
2. `webhook.rs`가 원본 HTTP 본문에 대해 `X-Hub-Signature-256`을 상수 시간으로 검증합니다. 정상 서명의 `pull_request.opened`와 `pull_request.synchronize`만 `tokio::spawn`으로 넘기고 즉시 `202`를 반환합니다. 서명 불일치는 `401`, 무시하는 이벤트는 `200`, 처리 대상의 필수 필드가 잘못되면 `400`입니다.
3. App 모드에서는 `github_app.rs`가 서버에 저장한 키로 JWT를 서명하고, 설치 ID와 저장소 ID에 맞춰 토큰을 발급받습니다. `github.rs`는 이 토큰으로 PR 상태와 변경 파일을 조회합니다. 최대 40개 파일, 파일별 원본 patch 최대 4,000바이트, 직렬화한 파일 목록 약 24KB로 제한합니다.
4. `review.rs`가 리뷰 말투와 JSON 스키마를 지정해 선택한 모델 API(OpenAI Responses 또는 Gemini generateContent)를 호출합니다. PR에서 제공된 파일명만 지적 사항에 사용하고, 댓글을 게시하기 직전에 PR이 열려 있는지와 head SHA가 여전히 같은지 확인합니다. `github.rs`가 REST API로 요약과 줄 단위 인라인 코멘트를 하나의 PR 리뷰로 게시합니다. GitHub가 인라인 위치를 거부하면 같은 내용을 요약 본문에 담아 다시 게시합니다.

동시에 최대 8건을 처리하며 초과 요청에는 `503`을 반환합니다. 진행 중이거나 최근 게시에 성공한 동일 저장소·PR·head SHA의 중복 요청은 같은 프로세스 안에서 건너뜁니다. 진행 중인 작업과 중복 기록은 메모리에 있으므로 프로세스를 재시작하면 사라집니다. 외부 API에 실패한 작업은 오류를 기록하고 종료하며 재전송할 수 있습니다.

## 4. 접근 승인, 저장소 설정, 대화

### 사용 승인 (운영자가 허용한 소유자만 사용)

App 모드의 기본값은 `ACCESS_MODE=approval`입니다. 앱을 설치한 계정이나 조직(저장소 소유자)이 처음 이벤트를 보내면 서버는 요청을 `STATE_FILE`(기본 `state.json`)에 기록하고, 해당 PR에 승인 대기 안내를 한 번 남기고, `ADMIN_NOTIFY_URL`(Slack/Discord 호환 웹훅)이 있으면 운영자에게 알립니다. 승인 전에는 리뷰도, 대화 응답도 하지 않습니다. `ACCESS_MODE=open`이면 누구나 사용할 수 있고, PAT 모드의 기본값이 이쪽입니다.

`ADMIN_TOKEN`(16자 이상)을 설정하면 아래 관리 API를 쓸 수 있습니다. 토큰이 없으면 관리 API는 `404`입니다.

```sh
curl -H "Authorization: Bearer $ADMIN_TOKEN" https://서버주소/admin/requests
curl -X POST -H "Authorization: Bearer $ADMIN_TOKEN" https://서버주소/admin/approve/OWNER
curl -X POST -H "Authorization: Bearer $ADMIN_TOKEN" https://서버주소/admin/deny/OWNER
curl -X POST -H "Authorization: Bearer $ADMIN_TOKEN" https://서버주소/admin/revoke/OWNER
```

`APPROVED_OWNERS=me,my-org`로 시작할 때부터 허용할 소유자를 지정할 수 있습니다. 대기 요청은 최대 200건이며, 거절한 소유자의 요청은 조용히 무시합니다.

### 저장소별 설정

저장소 루트에 `.pr-reviewer.json`을 두면 됩니다. 설정은 PR의 **base 커밋**에서 읽으므로 PR 작성자가 같은 PR에서 규칙을 바꿀 수 없습니다. 모든 키는 선택 사항입니다.

```json
{
  "strictness": "assertive",
  "style": "차분한 존댓말로 써줘",
  "instructions": "에러 처리와 로깅 규칙을 우선 확인해줘",
  "ignore_paths": ["**/*.lock", "dist/**"],
  "path_instructions": [
    { "path": "src/api/**", "instructions": "입력 검증과 인증 누락을 꼼꼼히 봐줘" }
  ],
  "inline_comments": true,
  "suggestions": true,
  "diagram": true,
  "max_findings": 8,
  "wait_for_checks_secs": 60,
  "enabled": true
}
```

`strictness`는 `chill`(확실한 버그만, 기본)과 `assertive`(유지보수성, 테스트 누락, 스타일 포함)입니다. `ignore_paths`와 `path_instructions`의 패턴은 `*`, `**`, `?`를 지원합니다. `wait_for_checks_secs`는 CI 검사가 끝나기를 최대 300초까지 기다린 뒤 그 결과를 리뷰에 반영합니다.

### 리뷰에 쓰는 맥락

모델에는 diff 외에 PR 제목과 설명, `Fixes #N` 형태로 연결된 이슈(최대 3건), head 커밋의 파일 목록(최대 300개), 변경 파일 전체 내용(최대 5개, 파일당 8KB), 해당 커밋의 CI 검사 주석(경고와 실패, 최대 30건)이 함께 전달됩니다. 저장소 전체를 색인하거나 코드 그래프를 만들지는 않습니다. 서버에서 린터나 스캐너를 직접 실행하지도 않고, 저장소 CI가 이미 만든 검사 결과만 읽습니다.

이 맥락을 읽으려면 GitHub App에 **Contents: Read-only**와 **Checks: Read-only** 권한이 필요합니다. 앱에 권한이 없으면 서버가 자동으로 기본 권한으로 다시 시도하고, 맥락 없이 diff만으로 리뷰합니다. 필요 없다면 `REPO_CONTEXT=false`, `CHECK_ANNOTATIONS=false`로 끌 수 있습니다.

### 대화와 학습

GitHub App에 **Issues: Read-only**를 설정하고 **Subscribe to events**에 **Pull request review comment**, **Issue comment**를 추가하세요(`installation` 이벤트는 자동으로 전달됩니다).

- 봇의 인라인 코멘트에 답글을 달면 봇이 그 스레드의 코드와 대화를 보고 답합니다.
- PR 대화 탭에서 `@앱이름 질문`처럼 멘션하면 현재 diff를 보고 답합니다.
- 답글에서 "앞으로 이런 건 지적하지 마"처럼 지속적인 선호를 말하면 저장소별 규칙으로 기억해 이후 리뷰에 반영합니다(저장소당 최대 20개).

비용과 악용을 막기 위해 댓글 작성자가 저장소 `OWNER`, `MEMBER`, `COLLABORATOR`일 때만 응답하고 학습합니다. 봇 계정이 보낸 이벤트는 무시합니다. PAT 모드에서는 PAT 소유자 본인의 댓글에는 응답하지 않습니다.

## 다운로드 사이트

저장소의 `site/`는 [공개 설치 안내 페이지](https://samsamsam678.github.io/samsamsamsam/)의 소스입니다. 기존 GitHub App을 바로 설치하거나, 자체 서버를 운영하려면 하단의 macOS(Apple Silicon) 테스트 ZIP을 받을 수 있습니다.
