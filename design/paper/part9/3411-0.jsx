(
    <div style={{ backgroundColor: '#F9F9F9', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', fontSynthesis: 'none', gap: '20px', height: '900px', MozOsxFontSmoothing: 'grayscale', overflow: 'clip', overflowWrap: 'anywhere', padding: '40px', WebkitFontSmoothing: 'antialiased', width: '720px' }}>
      <div style={{ boxSizing: 'border-box', color: '#000000', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '26px', fontWeight: 700, lineHeight: '32px' }}>
        모바일 보드 메모 (2026-11-30)
      </div>
      <div style={{ backgroundColor: '#FFFFFF', borderColor: '#ECECEC', borderRadius: '20px', borderStyle: 'solid', borderWidth: '1px', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '8px', paddingBlock: '18px', paddingInline: '20px' }}>
        <div style={{ boxSizing: 'border-box', color: '#000000', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '15px', fontWeight: 700, lineHeight: '20px' }}>
          확정 (병준 2026-11-30)
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 하단 탭 4개: Bots · Threads · Inbox · Library
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · GOAT 1의 Pulls · Usage는 탭이 아니라 왼쪽 위 계정 버튼 메뉴에 (Pull requests · Usage · Settings 같은 높이). 누르면 뒤로 버튼 있는 화면이 쌓임 (A3 → U2 · U1)
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 파란색은 "나를 부름" 점 하나만 (#0169CC). 사용량 차트 색에도 파랑 안 씀
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 봇 얼굴은 모든 보드에서 GOAT 1 얼굴 엔진(face.ts · faceHead.ts · GoatBotFace) 그대로. 이니셜·이모지·일반 동그라미 없음
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 홈 맨 위 "Now" 줄 (A1 · F1): 카드 최대 3개, 나를 부르는 일 먼저(파란 점, 한 줄 질문, Answer), 그다음 도는 스레드(Working 3m · 기기 · 제공사). 둘 다 없으면 줄째 숨김
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 스레드 행은 두 줄, GOAT 1 ThreadListV2 그대로 (제목 + 상태 · 프로젝트 · via · PR · 기기 · 제공사). 미리보기 줄 없음. 데스크톱도 같음
        </div>
      </div>
      <div style={{ backgroundColor: '#FFFFFF', borderColor: '#ECECEC', borderRadius: '20px', borderStyle: 'solid', borderWidth: '1px', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '8px', paddingBlock: '18px', paddingInline: '20px' }}>
        <div style={{ boxSizing: 'border-box', color: '#000000', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '15px', fontWeight: 700, lineHeight: '20px' }}>
          근거: GOAT 1 모바일 @ 916b5ccc1b2
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 색: generated-uniwind-themes.css 라이트 (screen #FFF, foreground #0D0D0D, muted #5D5D5D, border #ECECEC, focus #0169CC, 봇 말풍선 #EEE, 내 말풍선 #0D0D0D)
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 글자: src/lib/typography.ts (13/17 label, 16/23 body, 18/23 headline …)
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 모양: designTokens.ts (card 16, iOS group 24, toast 26, glass 32), 승인·질문 카드 20
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 스레드 행: thread-list-v2-row-appearance.ts (px 20 · py 10, 아이콘 15), 승인 버튼 문구: PendingApprovalCard.tsx (Allow once · Allow session · Decline)
        </div>
      </div>
      <div style={{ backgroundColor: '#FFFFFF', borderColor: '#ECECEC', borderRadius: '20px', borderStyle: 'solid', borderWidth: '1px', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '8px', paddingBlock: '18px', paddingInline: '20px' }}>
        <div style={{ boxSizing: 'border-box', color: '#000000', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '15px', fontWeight: 700, lineHeight: '20px' }}>
          열린 질문
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 휴대폰에서 브라우저·컴퓨터 유즈 넘겨받기(Take over) 허용, 아니면 보기 + 보안 입력만
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 잠금 화면 알림 한 줄: 기기가 E2E로 암호화한 요약 / "GOAT needs you"만
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · iOS Live Activity · 사용량 위젯을 첫 판에
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 알림 기본값: needs you 켬, 봇 결과 켬, 스레드 끝남 = 내가 시작한 것만 (S1에 그렇게 그림)
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 휴대폰 설정 범위: 계정 · 외관 · 언어 · 알림 · 짝지은 기기만
        </div>
      </div>
      <div style={{ backgroundColor: '#FFFFFF', borderColor: '#ECECEC', borderRadius: '20px', borderStyle: 'solid', borderWidth: '1px', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '8px', paddingBlock: '18px', paddingInline: '20px' }}>
        <div style={{ boxSizing: 'border-box', color: '#000000', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '15px', fontWeight: 700, lineHeight: '20px' }}>
          나중에
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · 다크 모드 보드
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · Android(Material) 변형, Fold8은 M6·M7만 있음
        </div>
        <div style={{ boxSizing: 'border-box', color: '#2B2B2B', fontFamily: '"Inter", system-ui, sans-serif', fontSize: '14px', lineHeight: '20px' }}>
          · Library 아래 파일 미리보기 보드는 C2 마크다운만
        </div>
      </div>
    </div>
  )