# 코드리뷰 봇 운영 점검표

점검일은 2026-12-16입니다. 체크는 해당 항목의 통과를 확인했을 때 표시합니다.

## 설치와 운영

- [x] 공개 설치 페이지에 GitHub 설치 버튼이 표시되고 `codesamsamsami` 앱의 설치 경로를 가리킨다.
- [x] GitHub App이 설치된 계정 또는 조직이 API에서 조회된다. 현재 2곳이다.
- [x] 봇 서버의 관리 API가 응답하고 승인 대기 목록을 반환한다. 현재 0건이다.
- [x] ngrok 터널이 실행 중이며 봇 서버 포트를 가리킨다.
- [ ] 새 설치의 첫 PR에서 사용 승인 요청이 등록되고 승인 후 리뷰가 시작된다. 이번 점검에서는 새 설치와 승인을 실행하지 않았다.

## 리뷰와 댓글 호출

- [x] 로컬 Rust 테스트 29개가 통과했다. 웹훅 서명, 승인 흐름, 인라인 리뷰, 댓글 스레드 응답을 포함한다.

- [x] GitHub App이 PR 변경, 인라인 리뷰 댓글, PR 일반 댓글 이벤트를 구독한다.
- [x] PR 일반 댓글 이벤트를 위해 GitHub App에 저장소 `Issues` 읽기 권한을 설정했다.
- [x] 개인 계정 설치에서 새 `Issues` 읽기 권한을 승인했고 GitHub API에 반영됐다.
- [x] 12th-DHC 조직 설치의 `Issues` 읽기 권한이 GitHub API에 반영됐다.
- [x] [dhc-fe PR #56](https://github.com/12th-DHC/dhc-fe/pull/56)에서 새 서버로 `@codesamsamsami 리뷰해줘`를 테스트했다. 서버가 웹훅을 HTTP 202로 수신했고, 봇 계정이 [리뷰](https://github.com/12th-DHC/dhc-fe/pull/56#pullrequestreview-6366116343)와 [statistics.ts 12행 인라인 댓글](https://github.com/12th-DHC/dhc-fe/pull/56#discussion_r4941835357) 1건을 현재 PR 커밋에 게시했다.
- [x] [테스트 PR의 멘션 댓글](https://github.com/samsamsam678/health-room/pull/11#issuecomment-7760937924)이 `issue_comment` 웹훅으로 전달됐고 봇 서버가 HTTP 202로 수신했다.
- [ ] 실제 PR을 열거나 커밋을 올리면 봇 계정으로 새 리뷰가 게시된다. 이번 점검에서는 테스트 PR 이벤트를 만들지 않았다.
- [x] 댓글 잘림 방지 빌드로 [dhc-fe PR #56 재리뷰](https://github.com/12th-DHC/dhc-fe/pull/56#pullrequestreview-6366351582)를 실행했다. GitHub 원문에서 불완전한 지적을 제외했다는 안내와 인라인 댓글 0건을 확인했다. 완성된 인라인 지적이 게시되는지는 이 실행에서는 검증하지 못했다.
- [x] 잘린 설명을 모델에 다시 요청하고 교체된 설명을 인라인 리뷰로 게시하는 통합 테스트가 통과했다. 새 빌드의 [dhc-fe PR #56 재시험](https://github.com/12th-DHC/dhc-fe/pull/56#pullrequestreview-6366747375)에서도 [인라인 댓글](https://github.com/12th-DHC/dhc-fe/pull/56#discussion_r4942344858)의 실패 조건, 영향, 수정 제안이 끝까지 게시된 것을 확인했다. 이 실서비스 실행에서는 첫 생성이 검증을 통과했다.
- [x] 개인 계정의 테스트 PR 대화 탭에서 `@codesamsamsami`를 멘션했고, 같은 PR에 [봇 계정의 요약 답글](https://github.com/samsamsam678/health-room/pull/11#issuecomment-7760959130)이 게시됐다.
- [ ] 봇의 인라인 리뷰 댓글에 답글을 달면 같은 스레드에 답변이 달린다. 이번 점검에서는 실제 답글을 게시하지 않았다.

## 배포 파일

- [x] 공개 페이지가 GitHub 설치를 먼저 표시하고 자체 서버 운영용 테스트 빌드를 아래에 표시한다.
- [x] 공개 macOS ZIP을 내려받아 계산한 SHA-256이 사이트에 표시된 값과 일치한다.
