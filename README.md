# GitHub PR Reviewer

Rust 웹훅 서버가 GitHub PR의 변경 사항을 가져오고, OpenAI Responses API로 요약과 파일별 지적 사항을 생성해 PR 대화 탭에 댓글 하나로 게시합니다. GitHub App 모드에서는 앱 이름의 봇 계정이 댓글을 게시합니다.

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
| `OPENAI_API_KEY` | 모델에 접근할 수 있는 OpenAI API 프로젝트 키입니다. |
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

## 3. 처리 흐름

1. `config.rs`가 실행에 필요한 설정을 읽고 `main.rs`가 HTTP 클라이언트와 axum 라우터를 연결합니다.
2. `webhook.rs`가 원본 HTTP 본문에 대해 `X-Hub-Signature-256`을 상수 시간으로 검증합니다. 정상 서명의 `pull_request.opened`와 `pull_request.synchronize`만 `tokio::spawn`으로 넘기고 즉시 `202`를 반환합니다. 서명 불일치는 `401`, 무시하는 이벤트는 `200`, 처리 대상의 필수 필드가 잘못되면 `400`입니다.
3. App 모드에서는 `github_app.rs`가 서버에 저장한 키로 JWT를 서명하고, 설치 ID와 저장소 ID에 맞춰 토큰을 발급받습니다. `github.rs`는 이 토큰으로 PR 상태와 변경 파일을 조회합니다. 최대 40개 파일, 파일별 원본 patch 최대 4,000바이트, 직렬화한 파일 목록 약 24KB로 제한합니다.
4. `review.rs`가 리뷰 말투와 JSON 스키마를 지정해 OpenAI Responses API를 호출합니다. PR에서 제공된 파일명만 지적 사항에 사용하고, 댓글을 게시하기 직전에 PR이 열려 있는지와 head SHA가 여전히 같은지 확인합니다. `github.rs`가 REST API를 통해 댓글을 게시합니다.

동시에 최대 8건을 처리하며 초과 요청에는 `503`을 반환합니다. 진행 중이거나 최근 게시에 성공한 동일 저장소·PR·head SHA의 중복 요청은 같은 프로세스 안에서 건너뜁니다. 진행 중인 작업과 중복 기록은 메모리에 있으므로 프로세스를 재시작하면 사라집니다. 외부 API에 실패한 작업은 오류를 기록하고 종료하며 재전송할 수 있습니다.

## 다운로드 사이트

저장소의 `site/`에는 정적 다운로드 페이지와 기존 PAT 방식의 macOS 실행 패키지가 있습니다. 폴더 전체를 정적 호스트에 제공하면 상대 다운로드 경로가 작동합니다. 앱의 설치 URL은 GitHub App 등록과 서버 배포 후 별도로 공유합니다.
