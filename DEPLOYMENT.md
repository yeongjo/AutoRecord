# AutoRecord Windows 배포

새 채팅에서도 이 프로젝트 폴더를 열고 **“DEPLOYMENT.md를 읽고 현재 코드를 패치 버전 올려 배포해 줘”**라고 요청하면 된다. 루트 `AGENTS.md`에서도 이 문서를 안내한다.

## 배포 위치와 파일

- 공개 저장소: https://github.com/yeongjo/AutoRecord
- 최신 릴리즈: https://github.com/yeongjo/AutoRecord/releases/latest
- 앱 업데이트 주소: https://github.com/yeongjo/AutoRecord/releases/latest/download/latest.json
- 플랫폼: Windows x64, 사용자별 NSIS 설치.
- 업로드 파일: `AutoRecord_<버전>_x64-setup.exe`, 같은 이름의 `.sig`, `latest.json`.
- 로컬 작업 폴더는 Git 저장소가 아닐 수도 있다. 공개 저장소 `main`에는 소스도 있지만, 녹화·프로젝트·`.release-keys/`·모델·FFmpeg는 올리지 않는다. 릴리즈 태그는 배포 저장소에서 생성한다.

## 준비

이 개발 PC에는 Node.js, Rust, Visual Studio C++ 빌드 도구, GitHub CLI와 모델·미디어 자산이 준비되어 있다. 다른 PC에서는 `desktop/README.md`, `native/yamnet/README.md`, `native/speech/README.md`를 따라 준비하고 `desktop/`에서 `npm.cmd ci`를 실행한다.

원래 서명 키는 루트 `.release-keys/updater.key`, 검증 공개키는 `desktop/src-tauri/tauri.conf.json`의 `plugins.updater.pubkey`에 있다. 개인키는 별도로 안전하게 백업한다. **개인키 내용이나 인증 토큰을 출력하거나 업로드하지 않는다. 키를 새로 만들거나 공개키를 바꾸면 기존 설치 앱이 새 업데이트를 검증하지 못한다.**

`gh api user --jq .login`으로 계정이 `yeongjo`인지 확인한다. 네트워크 제한 환경에서 인증 오류처럼 보이면 네트워크 접근 권한으로 재시도한다. 실제 인증 만료일 때만 `gh auth login`으로 재인증한다.

## 버전업과 검증

1. `gh api repos/yeongjo/AutoRecord/releases/latest --jq .tag_name`으로 공개 최신 버전을 확인한다. 별도 요청이 없으면 현재 버전과 공개 최신 버전보다 높은 패치 버전을 사용한다. 이미 배포한 버전의 파일을 덮어쓰지 않는다.
2. 다음 파일의 앱 버전을 동일하게 변경한다. 내부 backend/recorder 라이브러리 버전을 함께 바꿀 필요는 없다.
   - `desktop/src-tauri/tauri.conf.json`: `version`
   - `desktop/src-tauri/Cargo.toml`: 앱 package version
   - `desktop/src-tauri/Cargo.lock`: `autorecord-desktop` 항목의 version
   - `desktop/package.json`: `version`
   - `desktop/package-lock.json`: 최상위와 `packages[""]`의 version
3. `desktop/release-notes.md`를 현재 코드의 변경점으로 갱신한다. 변경 기록이 없으면 실제 코드와 관련 README를 확인하고, 확인되지 않은 기능을 작성하지 않는다.
4. 프로젝트 루트에서 실행한다.

```powershell
node --test desktop/src/*.test.mjs
cargo test --manifest-path native/backend/Cargo.toml --locked
```

이 검사는 실제 녹화·모델 추론·설치 검사를 대신하지 않는다. 필요하면 관련 README의 물리 검증을 추가한다. 사용자 녹화나 프로젝트를 변경하거나 삭제하지 않는다.

## 빌드와 공개

프로젝트 루트에서:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File desktop/release.ps1 -Publish
```

`-Publish`를 생략하면 빌드와 로컬 `release/latest.json` 생성까지만 한다. 이 스크립트는 네이티브 프로그램, 프런트엔드, NSIS 설치 파일, 업데이트 서명을 만들고 `gh release create`로 공개 릴리즈를 생성한다. 서명 키 경로는 빌드 프로세스의 환경변수로 전달한다.

Cargo 출력 폴더는 PC 설정에 따라 다르다. 현재 스크립트는 `cargo metadata`의 `target_directory`를 사용한다. 이전 배포 당시에는 `%USERPROFILE%\.cargo-target\release\bundle\nsis\`였다. 그 폴더에는 다른 앱도 있을 수 있으므로 **이번 버전 AutoRecord 파일만** 사용한다. 설치 파일은 음성 인식 모델을 포함하므로 크고 압축에 수 분 걸릴 수 있다.

네트워크 제한 환경에서는 Rust 의존성·NSIS 다운로드와 GitHub 업로드에 네트워크 접근 권한이 필요하다. 사용자 배포 요청 범위 안에서 수행한다. 실패하면 원인을 해결해 재시도하되, 이미 공개된 같은 버전의 파일이나 `latest.json`을 임의로 덮어쓰지 않는다. 부분 릴리즈가 남았다면 상태부터 확인한다.

## 공개 후 확인

```powershell
gh release view v<버전> --repo yeongjo/AutoRecord --json url,isDraft,isPrerelease,assets
```

- 일반 공개 릴리즈인지, 설치 파일·서명·`latest.json` 세 파일이 있는지 확인한다.
- 공개 업데이트 주소를 실제 HTTP 요청으로 읽어 `version`, `windows-x86_64` 다운로드 URL, 서명이 로컬 `release/latest.json`과 일치하는지 확인한다.
- 공개 설치 파일을 다운로드하여 SHA-256이 로컬 빌드와 일치하는지 확인한다. GitHub 자산의 digest도 비교할 수 있다.
- 사용자에게 릴리즈 링크, 버전, 검사 결과와 미검증 범위를 보고한다.

앱은 시작 시·매시간 새 버전을 확인하고 서명 검증 후 다운로드한다. 사용자가 **업데이트 후 재시작**을 누르면 백엔드의 작업 상태를 다시 확인하고 설치한다. 개발 빌드는 업데이트를 확인하지 않는다. 기존 설치 앱은 다음 확인 때 높은 버전의 공개 릴리즈를 감지한다.

실제 구버전→신버전 설치·재시작, 다른 PC에서 설치, 장시간 녹화는 별도 검증 항목이다. 업데이트 서명은 Windows Authenticode 코드 서명과 다르며, 현재 설치 파일은 Authenticode 인증서가 없어 SmartScreen 경고가 나올 수 있다.

## 최근 배포 기록

- 2026-12-13 [v0.1.8](https://github.com/yeongjo/AutoRecord/releases/tag/v0.1.8) 공개 완료.
- Windows x64 설치 파일, 서명, latest.json의 로컬 SHA-256이 GitHub 공개 파일의 SHA-256과 일치했다.
- 설치 파일 SHA-256은 `c0a6d6261da8603980ebb0db2320edb543d2273f50f779a1af82157c2fa28af9`이다.
- 자동 업데이트 주소가 0.1.8과 일치하는 설치 파일 주소 및 서명을 제공한다. 실제 앱에서 업데이트를 설치하는 과정은 미검증이다.

- 2026-10-18: [v0.1.1](https://github.com/yeongjo/AutoRecord/releases/tag/v0.1.1) 공개 완료.
- 설치 파일: 514,994,471바이트(약 491MiB). 기존 서명 키 사용.
- 프런트엔드 테스트 57개, 백엔드 테스트 38개 통과. 별도 음성 인식 테스트 3개는 기본 검사에서 제외.
- 공개 `latest.json`과 로컬 manifest 일치, 공개 설치 파일 다운로드 후 SHA-256 일치 확인.
- 설치 파일 SHA-256: `605a060d311b9d86fc593400de0d9f38fe0cf72331dcb443ce78d817ff2a848d`.
- 실제 구버전에서 설치·재시작하는 전체 과정과 다른 PC 설치는 미검증.
