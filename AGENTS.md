# 코드리뷰 봇 작업 규칙

- 서버는 Rust와 axum을 사용합니다. 인증 변경에서는 앱 설치 토큰을 해당 저장소로 한정합니다. 앱 이벤트에 개인 PAT를 사용하지 않습니다.
- 변경과 선언 묶음 사이에 빈 줄을 두고, 동작과 값의 이름으로 의도를 드러냅니다. 조건이 맞지 않으면 가능한 한 일찍 반환합니다.
- 사용자가 명시적으로 요청했을 때만 주석을 추가합니다.
- 실제 `.env` 파일, 개인 키, 발급된 토큰을 커밋하거나 배포 파일에 넣지 않습니다.
- 같은 PR과 커밋에 대한 중복 처리 방지와, 댓글 게시 전 최신 커밋 확인을 유지합니다.
- 다운로드 사이트를 변경할 때는 `site/AGENTS.md`와 `site/agent.md`를 읽습니다. 작은따옴표와 기존 export 규칙은 JavaScript, TypeScript, JSX에 적용합니다.
- 서버 변경은 `cargo fmt --check`, `cargo test --locked`와 `cargo clippy --locked --all-targets -- -D warnings`로 확인합니다.
