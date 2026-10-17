# USB(QuickTime) 미러링 검증 기록 (폐기)

처음에는 저지연을 위해 QuickTime 방식(USB vendor 인터페이스로 H.264 수신,
[quicktime_video_hack](https://github.com/danielpaulus/quicktime_video_hack))을 Windows에서 검증했다.
결론: **Windows 배포용으로는 부적합**해서 AirPlay(UxPlay) 방식으로 전환했다.

## 확인된 것
- iPhone 8 / iOS 15.6에서 QuickTime 모드 활성화(vendor control request)는 Windows에서 동작한다.
  WinUSB(Zadig)로 장치를 열면 config 5(QuickTime)가 생기고 `screen_mirroring_enabled:true`가 된다.
- qvh는 Windows에서 그대로는 안 돌아간다. 고친 두 가지 (`qvh-windows-experiment.patch`):
  1. `OpenDevice`가 PC의 모든 USB 장치를 열다가 WinUSB가 아닌 장치에서 `bad access`로 반복이 중단됨 -> Apple VID/PID만 열도록 필터.
  2. `EnableQTConfig`가 이미 활성화된 경우 장치 핸들/컨텍스트를 닫지 않고 반환 -> WinUSB는 장치당 핸들이 하나라 다음 open이 `bad access`.

## 막힌 지점
- 영상을 받으려면 활성 config를 1에서 5로 바꿔야 하는데, **Windows의 libusb/WinUSB는 `SetConfiguration`을 지원하지 않는다**
  (`libusb: not supported [code -12]`). WinUSB는 첫 번째 config만 쓴다.
- Microsoft의 우회: 복합 장치에서는 Usbccgp가 하드웨어 키의 `OriginalConfigurationValue`(REG_DWORD, `bConfigurationValue`)로
  config를 고른다 (Apple 드라이버도 이 값을 쓴다). 하지만 QT 모드는 드라이버를 바꾸면(재열거) 사라지고,
  Apple 드라이버 상태에서는 libusb로 열 수 있는 인터페이스가 없어 활성화 요청을 보낼 수 없다.
- 기존 Windows 포트(chotgpt/quicktime_video_hack_windows)는 libusb-win32 필터 드라이버를 쓰며
  Apple Mobile Device Support와 충돌한다고 안내한다.

## 배포 관점의 결론
USB 방식은 사용자 PC마다 **드라이버 설치(관리자 권한, 서명 이슈)** 가 필요하고 Apple 드라이버/iTunes와 충돌할 수 있다.
AirPlay 방식은 설치가 필요 없고 지연도 쓸 만해서(HW 디코드 + 동기화 끔) 채택했다.
