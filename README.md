# scrcpy-ios

scrcpy처럼 iPhone 화면을 Windows PC에 미러링하는 도구. 드라이버 설치가 필요 없다.
[UxPlay](https://github.com/FDH2/UxPlay)(AirPlay 수신기)를 저지연 설정으로 묶어 실행하는 런처다.

- 대상: Windows 10/11 x64, iPhone (iPhone 8 / iOS 15.6, iPhone X / iOS 16.7에서 검증)
- 방식: AirPlay (같은 Wi-Fi), 하드웨어 H.264 디코드(D3D11), 영상 동기화 끔
- 라이선스: GPL-3.0 (UxPlay와 동일)

## 사용

```
scrcpy-ios.exe
```

1. PC와 iPhone을 **같은 Wi-Fi**에 연결한다 (게스트망/AP 격리 제외).
2. `scrcpy-ios.exe` 실행(더블클릭). Windows 방화벽 팝업이 뜨면 **개인 네트워크 허용**.
3. iPhone에서 화면 아래를 위로 쓸어 **제어 센터 -> 화면 미러링 -> `scrcpy-ios`** 선택.
4. 미러링 중에는 iPhone 화면이 켜져 있어야 한다. 설정 -> 디스플레이 및 밝기 -> 자동 잠금을 길게/안 함으로 둔다.

옵션 없이(더블클릭으로) 실행하면 Bluetooth 마우스와 키보드가 켜지고, 콘솔 창 없이 **트레이 아이콘**으로 동작한다.
- 아이콘의 점: 회색=Bluetooth 대기, 주황=Bluetooth 연결, 초록=미러링 중, 파랑=포인터 보정 중. 마우스를 올리면 상태가 보이고, 연결이 바뀌면 알림이 뜬다.
- 왼쪽 클릭: 미러링 창을 앞으로. 오른쪽 클릭 메뉴: PC 클립보드 붙여넣기, 포인터 보정, **이 PC 점검**, 로그 열기, 재시작, 종료.
- 로그는 `%LOCALAPPDATA%\scrcpy-ios\scrcpy-ios.log`에 남는다. 콘솔에서 옵션을 주어 실행하면 지금처럼 콘솔에 출력된다(트레이는 `--no-tray`로 끔).
- 처음 실행해서 포인터 보정값이 없으면, 미러링과 Bluetooth가 연결되는 대로 자동으로 보정한다(약 1분).
- 미러링 창은 처음 뜰 때 화면 높이의 90 % 크기로 왼쪽에 놓인다(`--no-fit`으로 끔).

옵션은 `scrcpy-ios.exe --help` 참고. 자주 쓰는 것:

| 옵션 | 설명 |
|---|---|
| `-n, --name <이름>` | iPhone 목록에 보이는 이름 |
| `--fps <N>` | 최대 프레임 (기본 60) |
| `--software` | 하드웨어 디코드가 안 될 때 소프트웨어 디코드 |
| `--sync` | 오디오/영상 동기화 켬 (지연 증가) |
| `--ble-mouse` | iPhone을 Bluetooth 마우스로 제어 (아래) |
| `--keyboard` | `--ble-mouse`와 함께: PC 키보드 입력과 클립보드 붙여넣기 |
| `--calibrate` | `--ble-mouse`와 함께: 포인터 이동량을 자동 측정해 저장 |
| `--doctor` | 이 PC의 흔한 문제(Bonjour, Wi-Fi 패킷 통합, 가상 어댑터, 방화벽, Bluetooth)를 점검하고 종료 |
| `--no-tray` | 트레이 아이콘 없이 실행 |
| `--no-fit` | 미러링 창 크기를 화면에 맞추지 않음 |
| `--no-reannounce` | Bonjour 등록 감시(목록에서 사라지면 자동 재시작)를 끔 |
| `-- <args>` | 나머지는 UxPlay로 그대로 전달 |

Alt+Enter 로 전체 화면 전환.

## 마우스 제어 - Bluetooth 방식 (권장)

PC를 iPhone에 **Bluetooth 마우스**로 보여 주고, 미러링 창 위의 마우스 움직임을 iPhone의 AssistiveTouch 포인터로 옮긴다.
클릭=탭, 누른 채 끌기=**실시간 드래그**, 길게 누르기, 휠=스크롤이 되고, 앱 설치나 서명이 필요 없다.
우클릭과 휠 클릭은 iPhone의 버튼으로 전달되어 홈, 앱 전환기 같은 동작에 연결할 수 있다.

**1회 설정**
1. `scrcpy-ios.exe` 를 옵션 없이 실행한다 (또는 `--ble-mouse`).
2. iPhone 설정 -> Bluetooth에서 이 PC 이름(`WIN-...`)을 눌러 페어링한다. 이후에는 약 1초 만에 자동으로 다시 연결된다.
3. 설정 -> 손쉬운 사용 -> 터치 -> **AssistiveTouch**를 켜고 "포인터 장치"를 사용한다. "터치 제스처 수행"도 켜 둔다.
4. 포인터를 보정한다 (1~2분). 처음 실행이면 자동으로 하고, 다시 하려면 트레이 메뉴 **Calibrate pointer**(또는 `--ble-mouse --calibrate`).
   포인터가 이동하는 거리를 미러링 창 캡처로 자동 측정해서 `%LOCALAPPDATA%\scrcpy-ios\pointer-gain.txt`에 저장하고, 이후에는 이 값을 쓴다.
   - 보정 중에는 창을 최소화하거나 크기를 바꾸지 말고, iPhone과 마우스를 만지지 않는다. 다른 창이 덮어도 괜찮다.
   - iPhone은 **밝고 움직임 없는 화면**(설정 목록, 빈 메모 등)에 둔다. 포인터가 보여야 측정된다.
   - **추적 감도 슬라이더**(손쉬운 사용 -> 터치 -> AssistiveTouch)를 바꾸면 이동량이 크게 달라지므로 다시 보정한다. 보정하지 않으면 클릭이 수 cm씩 어긋난다.
5. (선택) AssistiveTouch -> 장치 -> 이 PC -> 추가 버튼에서 **우클릭(버튼 2)** 과 **휠 클릭(버튼 3)** 에 홈, 앱 전환기 등을 지정한다.

드래그 중에는 리포트를 하나 보낼 때마다 최신 마우스 위치로 다시 계획하고 x/y를 번갈아 움직여, 대각선이 계단 모양 없이 따라간다.
버튼을 누른 채 미러링 창 밖으로 나가서 떼도 PC의 실제 버튼 상태를 보고 iPhone의 손가락을 뗀다.

포인터는 상대 좌표라서 화면 가장자리에 밀어 위치를 맞춘다. 홈 버튼이 없는 iPhone은 화면 모서리가 둥글어서, 모서리로 밀면 포인터가
안쪽(iPhone X에서 약 11 pt)에 멈춰 클릭이 오른쪽 아래로 어긋났다. 그래서 모서리가 아니라 곧은 변(왼쪽 변은 위에서 1/4 지점,
위쪽 변은 왼쪽에서 16 % 지점)에 대고 축마다 따로 맞춘다.

**iPhone을 바꿔 쓸 때**
- PC 하나에 여러 iPhone을 페어링할 수 있지만, 마우스와 키보드 입력은 그때 Bluetooth로 연결된 iPhone으로 간다. 다른 iPhone을 쓸 때는 쓰던 iPhone의 Bluetooth를 끈다.
  응답하지 않는 iPhone은 1초 안에 감지해 건너뛰므로 다른 iPhone의 입력이 막히지 않는다.
- 보정값은 하나다. iPhone 8과 iPhone X처럼 화면 폭이 같은(375 pt) 기종끼리는 측정값이 1~2 %밖에 다르지 않았지만, 기종을 바꾸면 한 번 다시 보정하는 것이 안전하다.

**한계**
- 지연의 대부분은 AirPlay 영상 경로(약 200 ms)에서 생긴다. 입력 쪽(Bluetooth)은 수 ms 수준이라 줄여도 체감이 달라지지 않았다. 추적 감도를 올려도 지연은 그대로다.
- AssistiveTouch 포인터(회색 원)와 메뉴 버튼이 화면과 미러링 영상에 보인다.
- PC 키보드 입력은 `--keyboard`로 켠다 (아래 "PC 키보드 입력").
- iPhone 8 / iOS 15.6, iPhone X / iOS 16.7에서 검증했다. 가로 화면, Dynamic Island 기종, iPad, iOS 17 이상은 아직 확인하지 않았다. 보정은 가로 이동량이 세로에도 같다고 가정한다.
- 이 PC의 Bluetooth 어댑터가 LE 주변기기(peripheral) 역할을 지원해야 한다.

## PC 키보드 입력 (`--keyboard`)

`scrcpy-ios.exe --ble-mouse --keyboard` 로 실행하면 PC가 Bluetooth **키보드**도 겸한다. 미러링 창에 포커스가 있을 때 누른 키가 iPhone으로 전달된다.
iPhone은 일반 블루투스 키보드처럼 다루므로 화면 키보드가 사라지고, **한/영 키 또는 Caps Lock으로 한글/영어를 전환**해 입력한다 (iPhone에 한국어 키보드가 추가돼 있어야 한다).
- **처음 한 번**: iPhone 설정 -> Bluetooth에서 `WIN-...` 항목을 모두 지우고(내 기기, 다른 기기 양쪽) Bluetooth를 껐다 켠 뒤, **두 번째** `WIN-...` 항목(BLE)으로 다시 페어링한다. iPhone이 키보드 구성을 기억하기 때문이다.
  페어링 후 키 입력이나 마우스가 안 되고 프로그램이 `sending over Bluetooth timed out`을 출력하면, PC의 Bluetooth 설정에서 iPhone 항목을 지우고 프로그램을 다시 실행한 뒤 다시 페어링한다.
- 한/영 키는 짧은 Caps Lock으로 보낸다. iOS에서 Caps Lock은 한글과 영어만 오가고, Ctrl+Space는 이모티콘 키보드까지 순환한다
  (설정 -> 일반 -> 키보드 -> 하드웨어 키보드의 "Caps Lock 언어 전환"이 켜져 있어야 한다). Alt+Tab, Alt+F4, Alt+Enter(전체 화면), Windows 키는 Windows가 그대로 쓴다.
- **Ctrl+V**(또는 트레이 메뉴)로 **PC 클립보드의 글자를 iPhone에 입력**한다. 한글은 자모로 풀어 두벌식 키로 치고 iPhone이 다시 조합한다.
  영어와 한글이 섞여 있으면 중간에 Caps Lock으로 입력 언어를 바꾼다. 이모지와 그 밖의 문자는 빠진다. iOS에서 Ctrl+V는 원래 아무 동작도 하지 않는다(붙여넣기는 Cmd+V).
- **붙여넣기의 입력 언어**: iPhone은 지금 입력 언어를 알려 주지 않고(키보드 LED도 항상 0), "무조건 영어로" 바꾸는 키도 없다(LANG2를 무시한다).
  그래서 이 프로그램은 한/영 키, Caps Lock, 붙여넣기를 보고 언어를 따라가며, 프로그램을 띄운 직후처럼 모를 때는 **iPhone이 텍스트 첫 글자와 같은 언어라고 가정**한다.
  - 붙여넣기 전에 iPhone을 텍스트 첫 글자 언어로 맞춰 두면 된다.
  - 가정이 틀려 `안녕`이 `dkssud`처럼 들어갔다면, 그 뒤로도 반대로 따라가게 된다. **Ctrl+Space**를 한 번 누르면(입력 언어가 다음 키보드로 바뀌고) 프로그램이 짐작을 버린다.
    iPhone을 텍스트 첫 글자 언어로 다시 맞춘 뒤 붙여넣는다.
- 마우스로 화면 키보드를 누르고 싶으면 AssistiveTouch -> "화면 키보드 보기"를 켠다.
- 구현 메모: 마우스와 키보드는 **Bluetooth HID 서비스 두 개**로 나뉘어 있다(iPhone에는 장치 두 개로 보인다). 한 장치로 묶으면 둘 중 하나가
  "보조 용도"가 되는데, iOS가 각각 다르게 거부했다.
  - 마우스를 먼저 선언하면 iOS 15 backboardd가 키보드를 하드웨어 키보드로 등록하지 않는다(`Ignoring service with secondary keyboard usage`).
    키는 들어가지만 화면 키보드가 남고, 입력 언어를 바꿔도 키 배열이 바뀌지 않아 한글을 입력할 수 없었다.
  - 키보드를 먼저 선언하면 iOS 16(iPhone X)의 AssistiveTouch가 마우스 휠로 스크롤하지 않는다(iOS 15.6은 됐다).

## 터치 제어 - WebDriverAgent 방식 (선택)

PC 마우스로 iPhone을 조작한다. 미러링 창에서 **클릭=탭, 드래그=스와이프, 길게 누르기=롱프레스**.
iPhone에 [WebDriverAgent](https://github.com/appium/WebDriverAgent)(WDA)를 **직접 서명해 설치**해야 해서 선택 기능이다.

**1회 설정**
1. WDA 실행 앱(`WebDriverAgentRunner-Runner.zip`, [appium/WebDriverAgent 릴리스](https://github.com/appium/WebDriverAgent/releases))을 받아 `Payload/` 폴더에 넣고 `.ipa`로 묶는다. 이때 **`*.dSYM` 폴더는 지운다**(Sideloadly가 서명하다 실패한다).
2. [Sideloadly](https://sideloadly.io)로 Apple ID(무료 가능)로 서명해 iPhone에 설치하고, 설정 -> 일반 -> VPN 및 기기 관리에서 개발자를 신뢰한다.
3. 설치된 앱의 **번들 ID**를 확인한다 (`com.facebook.WebDriverAgentRunner.xctrunner.<TeamID>` 형태).

**사용**
```
scrcpy-ios.exe --touch --wda-bundle com.facebook.WebDriverAgentRunner.xctrunner.<TeamID>
```
- 번들에 `tools\ios.exe`([go-ios](https://github.com/danielpaulus/go-ios), MIT)가 필요하다 (`scripts\fetch-go-ios.ps1`). 개발자 디스크 이미지(DDI) 마운트, WDA 실행, 포트 포워딩은 자동으로 한다.
- 번들 ID는 환경 변수 `SCRCPY_IOS_WDA_BUNDLE`로 줄 수도 있다.

**한계 (WDA 구조상)**
- 무료 Apple ID로 서명한 WDA는 **7일 후 만료**되어 다시 서명해야 한다.
- 탭 한 번에 약 130~160 ms 지연이 있다 (WDA의 이벤트 합성 시간).
- WDA는 "누름-이동-뗌"을 **한 덩어리로만** 받는다. 그래서 드래그는 마우스를 **뗀 뒤에** iPhone에 전달되고(짧게 끌고 놓는 스크롤에 적합), 길게 누르기는 0.45초 이상 누르면 즉시 보내되 iPhone의 손가락은 `--long-press-ms`(기본 1000) 후에 뗀다. 눌러둔 채 끌어서 이동하는 조작(슬라이더, 아이콘 재배치 등)은 어렵다.
- iPhone을 재부팅하면 DDI 마운트가 풀리지만 다음 실행 때 자동으로 다시 마운트한다.
- iOS 17 이상은 터널 구성이 달라 아직 지원하지 않는다 (iOS 15.6에서 검증).

## 문제 해결

- 먼저 **`scrcpy-ios.exe --doctor`**(또는 트레이 메뉴 "Check this PC")로 아래 항목을 자동 점검한다.
- **iPhone에 이름이 안 보임**: 방화벽(개인 네트워크 허용), 같은 Wi-Fi인지, 공유기의 클라이언트 격리 여부, 백신 차단 확인. 아래 세 가지도 흔한 원인이다.
- **Intel Wi-Fi 카드의 "패킷 통합"(Packet Coalescing)**: 켜져 있으면 iPhone이 보내는 멀티캐스트(mDNS) 질의가 PC에 도착하지 않아 목록에 안 뜨거나 늦게 뜬다.
  장치 관리자 -> Wi-Fi 어댑터 -> 고급 -> "패킷 통합"을 사용 안 함으로 바꾼다 (관리자 PowerShell: `Set-NetAdapterAdvancedProperty -Name 'Wi-Fi' -DisplayName '패킷 통합' -DisplayValue '비활성화함'`).
- **VMware, VirtualBox, Hyper-V 같은 가상 어댑터**: PC 주소를 가상 어댑터의 것(`192.168.x.1`)으로 알려 목록에는 뜨는데 "연결할 수 없습니다"가 난다. 해당 어댑터를 사용 안 함으로 두고 다시 실행한다.
  실행할 때 이런 어댑터가 켜져 있으면 안내 문구를 출력한다.
- **목록에서 사라짐**: Wi-Fi가 바뀌거나 Bonjour 서비스가 재시작되면 등록이 떨어질 수 있다. 기본으로 켜진 감시(`--no-reannounce`로 끔)가 약 1분 안에 감지해 프로그램을 다시 시작한다.
  `dns-sd.exe`가 있어야 동작한다.
- **페어링 뒤 마우스/키보드가 안 됨**: 로그에 `sending over Bluetooth timed out`이 계속 나오면, iPhone과 PC 양쪽에서 서로를 지우고(PC: 설정 -> Bluetooth 장치) 프로그램을 다시 실행한 뒤 다시 페어링한다.
  iPhone에서는 **두 번째** `WIN-...` 항목(BLE)으로 연결한다.
- **휠 스크롤이 안 됨 (iOS 16)**: 예전 버전(마우스와 키보드를 한 서비스로 묶은 버전)으로 페어링한 경우다. iPhone에서 기기를 지우고 다시 페어링한다.
- **창이 안 뜸/바로 종료**: `scrcpy-ios.exe --software --debug` 로 확인.
- **영상이 멈춤**: iPhone 화면이 꺼지거나 잠기지 않았는지 확인.

## 빌드

필요: Windows 10/11 x64, [Rust](https://rustup.rs) (MSVC 빌드 도구), [MSYS2](https://www.msys2.org) (`C:\msys64`).

```
# 1) MSYS2 UCRT64 터미널에서 의존성 설치
pacman -S --needed git make diffutils mingw-w64-ucrt-x86_64-{gcc,cmake,ninja,nasm,openssl,libplist,gstreamer,gst-plugins-base,gst-plugins-good,gst-plugins-bad,gst-libav}

# 2) UxPlay를 고정 커밋으로 받아 패치(patches/)를 적용하고 빌드
bash scripts/setup-uxplay.sh

# 3) 최소 LGPL FFmpeg 빌드 (AAC-ELD/ALAC 디코더만, 소스는 자동 다운로드)
bash scripts/build-ffmpeg-min.sh

# 4) 런처 빌드 + 배포 폴더 생성 (PowerShell)
powershell -File scripts/package.ps1      # -> dist/scrcpy-ios/
```

`patches/`: UxPlay에 적용하는 패치 (`uxplay-audio-decoder-fallback.patch`, `uxplay-navigation-events.patch`). `docs/`: USB(QuickTime) 방식 검증 기록.

## 구조와 계획

- `src/main.rs` : UxPlay를 실행하는 런처 (프로토콜은 구현하지 않고 UxPlay를 그대로 사용)
- `src/ble.rs`, `src/pointer.rs`, `src/gain.rs`, `src/calibrate.rs`, `src/capture.rs` : Bluetooth 마우스/키보드(HID), 포인터 위치 계산, 이동량 표, 자동 보정, 미러링 창 캡처
- `src/keys.rs`, `src/keymap.rs`, `src/paste.rs` : PC 키보드 후킹과 HID 키 변환, 클립보드 붙여넣기(한글 두벌식 분해)
- `src/watchdog.rs` : Bonjour 등록 감시와 가상 어댑터 안내
- `src/tray.rs`, `src/doctor.rs`, `src/window.rs` : 트레이 아이콘과 메뉴, 환경 점검, 미러링 창 크기/제목
- `src/touch.rs`, `src/wda.rs`, `src/tools.rs` : WebDriverAgent 방식 터치
- `scripts/package.ps1` : 런처 + UxPlay + 필요한 DLL/GStreamer 플러그인을 한 폴더로 패키징
- `third_party/uxplay` : UxPlay 소스 (GPL-3.0, FDH2/UxPlay)
- `docs/touch-input-notes.md` : 입력 방식 검토와 측정 기록
- 예정: 가로 화면, Dynamic Island 기종과 iPad, iOS 17 이상 검증

## 라이선스 고지

- 이 프로젝트: GPL-3.0-or-later (`LICENSE`)
- 번들에 포함되는 서드파티(UxPlay, FFmpeg, GStreamer 등)의 버전/라이선스: `THIRD_PARTY_LICENSES.txt`, 전문은 `licenses\`
- 배포 번들은 `scripts\package.ps1`이 만든다. FFmpeg는 `scripts\build-ffmpeg-min.sh`로 직접 빌드한 최소 LGPL 빌드(aac/alac 디코더만)이고, ABI가 같은 FFmpeg 9.0.x DLL로 교체할 수 있다.
- UxPlay는 `renderers/audio_renderer.c`를 수정해 사용한다 (AAC 디코더 폴백, 시작 시 libav 필수 검사 제거). 수정분은 `patches/uxplay-audio-decoder-fallback.patch`이고, 고정 업스트림 커밋은 `scripts/setup-uxplay.sh`에 있다 (GPL-3.0 소스 제공 의무 충족).

## 감사

AirPlay 수신 구현은 [UxPlay](https://github.com/FDH2/UxPlay)와 그 기반 프로젝트(RPiPlay, shairplay)에 의존한다.
