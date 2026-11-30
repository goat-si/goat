(
    <div style={{ backgroundColor: '#FFFFFF', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', fontSize: '12px', fontSynthesis: 'none', lineHeight: '16px', MozOsxFontSmoothing: 'grayscale', overflow: 'clip', overflowWrap: 'anywhere', position: 'relative', WebkitFontSmoothing: 'antialiased' }}>
      <div style={{ backgroundColor: '#F3F3F4', boxSizing: 'border-box', display: 'flex', gap: '20px', height: '794px', left: '-172px', position: 'absolute', top: '50px', width: '800px' }}>
        <div style={{ backgroundColor: '#FFFFFF', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', flexShrink: '0', height: '794px', width: '390px' }}>
          <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: '0', gap: '6px', height: '52px', paddingInline: '8px' }}>
            <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '44px', justifyContent: 'center', width: '44px' }}>
              <svg width="20" height="20" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                <path d="M15 5l-7 7 7 7" fill="none" stroke="#0B0B0C" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </div>
            <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', flexGrow: '1', minWidth: '0px' }}>
              <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '4px', maxWidth: '100%' }}>
                <div style={{ boxSizing: 'border-box', minWidth: '0px', overflow: 'clip', whiteSpace: 'nowrap' }}>
                  <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '16px', fontVariationSettings: '"wght" 600', fontWeight: 600, lineHeight: '20px', whiteSpace: 'pre' }}>
                    Fix empty list fallback
                  </div>
                </div>
                <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                  <path d="M6 9l6 6 6-6" fill="none" stroke="#6B6B70" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" />
                </svg>
              </div>
              <div style={{ boxSizing: 'border-box', color: '#6B6B70', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '15px', whiteSpace: 'pre' }}>
                Perf lanes · 1/4 · Wicked
              </div>
            </div>
            <div style={{ alignItems: 'center', borderRadius: '22px', boxShadow: '#0B0B0C1F 0px 0px 0px 1px inset', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '44px', justifyContent: 'center', width: '44px' }}>
              <svg width="20" height="20" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                <rect x="3" y="4.5" width="18" height="15" rx="3" fill="none" stroke="#0B0B0C" strokeWidth="1.9" />
                <path d="M7.5 10l2.5 2-2.5 2M12.5 14.5h4" fill="none" stroke="#0B0B0C" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </div>
            <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '44px', justifyContent: 'center', width: '44px' }}>
              <svg width="20" height="20" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                <circle cx="5" cy="12" r="1.7" fill="#0B0B0C" />
                <circle cx="12" cy="12" r="1.7" fill="#0B0B0C" />
                <circle cx="19" cy="12" r="1.7" fill="#0B0B0C" />
              </svg>
            </div>
          </div>
          <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '14px', paddingInline: '16px', paddingTop: '14px' }}>
            <div style={{ alignSelf: 'end', backgroundColor: '#0B0B0C', borderRadius: '20px', boxSizing: 'border-box', maxWidth: '293px', paddingBlock: '9px', paddingInline: '14px' }}>
              <div style={{ boxSizing: 'border-box', color: '#FFFFFF', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '16px', lineHeight: '21px' }}>
                빈 목록이면 이전 목록 유지로
              </div>
            </div>
            <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '16px', lineHeight: '23px' }}>
              roster가 비어 들어오면 이전 목록을 그대로 두게 바꿨어요. 비어 있다는 이유로 화면을 지우지 않아요.
            </div>
            <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px' }}>
              <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                <rect x="3" y="4.5" width="18" height="15" rx="3" fill="none" stroke="#5D5D5D" strokeWidth="1.8" />
                <path d="M7.5 10l2.5 2-2.5 2M12.5 14.5h4" fill="none" stroke="#5D5D5D" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
              <div style={{ boxSizing: 'border-box', color: '#6B6B70', display: 'inline-block', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '13px', lineHeight: '18px' }}>
                Edited rosterStore.ts +18 −4 · ran 3 tests
              </div>
            </div>
            <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '16px', lineHeight: '23px' }}>
              수정 끝났어요. 스냅샷 1개를 갱신해도 될까요?
            </div>
            <div style={{ boxSizing: 'border-box', display: 'flex', gap: '8px' }}>
              <div style={{ backgroundColor: '#0B0B0C', borderRadius: '20px', boxSizing: 'border-box', height: '40px', paddingInline: '18px' }}>
                <div style={{ boxSizing: 'border-box', color: '#FFFFFF', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '15px', lineHeight: '40px' }}>
                  Update snapshot
                </div>
              </div>
              <div style={{ backgroundColor: '#ECECEE', borderRadius: '20px', boxSizing: 'border-box', height: '40px', paddingInline: '18px' }}>
                <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '15px', lineHeight: '40px' }}>
                  Show diff
                </div>
              </div>
            </div>
          </div>
          <div style={{ boxSizing: 'border-box', flexGrow: '1' }} />
          <div style={{ boxSizing: 'border-box', paddingBottom: '30px', paddingInline: '12px' }}>
            <div style={{ alignItems: 'center', backgroundColor: '#FFFFFF', borderRadius: '26px', boxShadow: '#0B0B0C0F 0px 0px 0px 1px inset, #0B0B0C0F 0px 1px 3px', boxSizing: 'border-box', display: 'flex', gap: '8px', height: '52px', paddingLeft: '18px', paddingRight: '8px' }}>
              <svg width="20" height="20" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                <path d="M12 5v14M5 12h14" fill="none" stroke="#0B0B0C" strokeWidth="2" strokeLinecap="round" />
              </svg>
              <div style={{ boxSizing: 'border-box', flexGrow: '1', minWidth: '0px', overflow: 'clip', whiteSpace: 'nowrap' }}>
                <div style={{ boxSizing: 'border-box', color: '#8F8F8F', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '17px', lineHeight: '22px', whiteSpace: 'pre' }}>
                  Message this pane
                </div>
              </div>
              <div style={{ alignItems: 'center', backgroundColor: '#FFFFFF', borderRadius: '18px', boxShadow: '#0B0B0C1F 0px 0px 0px 1px inset', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '36px', justifyContent: 'center', width: '36px' }}>
                <svg width="18" height="18" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                  <path d="M12 3c.6 4.2 2.8 6.4 7 7-4.2.6-6.4 2.8-7 7-.6-4.2-2.8-6.4-7-7 4.2-.6 6.4-2.8 7-7z" fill="#0B0B0C" />
                </svg>
              </div>
              <div style={{ alignItems: 'center', backgroundColor: '#0B0B0C', borderRadius: '18px', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '36px', justifyContent: 'center', width: '36px' }}>
                <svg width="16" height="16" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                  <path d="M12 19V5M5 12l7-7 7 7" fill="none" stroke="#FFFFFF" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round" />
                </svg>
              </div>
            </div>
          </div>
        </div>
        <div style={{ backgroundColor: '#FFFFFF', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', flexShrink: '0', height: '794px', width: '390px' }}>
          <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: '0', gap: '6px', height: '52px', paddingInline: '8px' }}>
            <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '44px', justifyContent: 'center', width: '44px' }}>
              <svg width="20" height="20" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                <path d="M15 5l-7 7 7 7" fill="none" stroke="#0B0B0C" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </div>
            <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', flexGrow: '1', minWidth: '0px' }}>
              <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '4px', maxWidth: '100%' }}>
                <div style={{ boxSizing: 'border-box', minWidth: '0px', overflow: 'clip', whiteSpace: 'nowrap' }}>
                  <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '16px', fontVariationSettings: '"wght" 600', fontWeight: 600, lineHeight: '20px', whiteSpace: 'pre' }}>
                    Perf Lane 6: Shell-snapshot
                  </div>
                </div>
                <svg width="14" height="14" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                  <path d="M6 9l6 6 6-6" fill="none" stroke="#6B6B70" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" />
                </svg>
              </div>
              <div style={{ boxSizing: 'border-box', color: '#6B6B70', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '12px', lineHeight: '15px', whiteSpace: 'pre' }}>
                Perf lanes · 2/4 · cc-02
              </div>
            </div>
            <div style={{ alignItems: 'center', borderRadius: '22px', boxShadow: '#0B0B0C1F 0px 0px 0px 1px inset', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '44px', justifyContent: 'center', width: '44px' }}>
              <svg width="20" height="20" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                <path d="M5 18.5V7a2.5 2.5 0 0 1 2.5-2.5h9A2.5 2.5 0 0 1 19 7v6.5a2.5 2.5 0 0 1-2.5 2.5H9z" fill="none" stroke="#0B0B0C" strokeWidth="1.9" strokeLinejoin="round" />
              </svg>
            </div>
            <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: 0, height: '44px', justifyContent: 'center', width: '44px' }}>
              <svg width="20" height="20" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
                <circle cx="5" cy="12" r="1.7" fill="#0B0B0C" />
                <circle cx="12" cy="12" r="1.7" fill="#0B0B0C" />
                <circle cx="19" cy="12" r="1.7" fill="#0B0B0C" />
              </svg>
            </div>
          </div>
          <div style={{ boxSizing: 'border-box', display: 'flex', flexDirection: 'column', gap: '1px', paddingBlock: '12px', paddingInline: '14px' }}>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              $ pnpm check:changed
            </div>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              {'  '}lint{'       '}ok{'   '}412 files
            </div>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              {'  '}typecheck{'  '}ok{'   '}apps/server
            </div>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              {'  '}vitest{'     '}1 failing
            </div>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              {'    '}shellSnapshot.cache.test.ts
            </div>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              {'      '}expected 3 entries, got 2
            </div>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              $ codex: reading shellSnapshot.ts
            </div>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              $ codex: editing test (step 9)
            </div>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              {'  '}- expect(cache.size).toBe(3)
            </div>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              {'  '}+ expect(cache.size).toBe(2)
            </div>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              $ pnpm vitest shellSnapshot
            </div>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              {'  '}✓ 14 passed (1.2s)
            </div>
            <div style={{ boxSizing: 'border-box', color: '#2B2B2E', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '12.5px', lineHeight: '18px', whiteSpace: 'pre' }}>
              ▍
            </div>
          </div>
          <div style={{ boxSizing: 'border-box', flexGrow: '1' }} />
          <div style={{ boxSizing: 'border-box', paddingBottom: '34px' }}>
            <div style={{ alignItems: 'center', backgroundColor: '#F6F6F7', borderTopColor: '#ECECEE', borderTopStyle: 'solid', borderTopWidth: '1px', boxSizing: 'border-box', display: 'flex', gap: '6px', height: '48px', paddingInline: '8px', width: '390px' }}>
              <div style={{ alignItems: 'center', backgroundColor: '#FFFFFF', borderRadius: '8px', boxShadow: '#0000002E 0px 0.5px 0px', boxSizing: 'border-box', display: 'flex', flexBasis: '0px', flexGrow: '1', height: '36px', justifyContent: 'center' }}>
                <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
                  esc
                </div>
              </div>
              <div style={{ alignItems: 'center', backgroundColor: '#FFFFFF', borderRadius: '8px', boxShadow: '#0000002E 0px 0.5px 0px', boxSizing: 'border-box', display: 'flex', flexBasis: '0px', flexGrow: '1', height: '36px', justifyContent: 'center' }}>
                <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
                  tab
                </div>
              </div>
              <div style={{ alignItems: 'center', backgroundColor: '#FFFFFF', borderRadius: '8px', boxShadow: '#0000002E 0px 0.5px 0px', boxSizing: 'border-box', display: 'flex', flexBasis: '0px', flexGrow: '1', height: '36px', justifyContent: 'center' }}>
                <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
                  ctrl
                </div>
              </div>
              <div style={{ alignItems: 'center', backgroundColor: '#FFFFFF', borderRadius: '8px', boxShadow: '#0000002E 0px 0.5px 0px', boxSizing: 'border-box', display: 'flex', flexBasis: '0px', flexGrow: '1', height: '36px', justifyContent: 'center' }}>
                <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
                  ↑
                </div>
              </div>
              <div style={{ alignItems: 'center', backgroundColor: '#FFFFFF', borderRadius: '8px', boxShadow: '#0000002E 0px 0.5px 0px', boxSizing: 'border-box', display: 'flex', flexBasis: '0px', flexGrow: '1', height: '36px', justifyContent: 'center' }}>
                <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
                  ↓
                </div>
              </div>
              <div style={{ alignItems: 'center', backgroundColor: '#FFFFFF', borderRadius: '8px', boxShadow: '#0000002E 0px 0.5px 0px', boxSizing: 'border-box', display: 'flex', flexBasis: '0px', flexGrow: '1', height: '36px', justifyContent: 'center' }}>
                <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
                  ←
                </div>
              </div>
              <div style={{ alignItems: 'center', backgroundColor: '#FFFFFF', borderRadius: '8px', boxShadow: '#0000002E 0px 0.5px 0px', boxSizing: 'border-box', display: 'flex', flexBasis: '0px', flexGrow: '1', height: '36px', justifyContent: 'center' }}>
                <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
                  →
                </div>
              </div>
              <div style={{ alignItems: 'center', backgroundColor: '#FFFFFF', borderRadius: '8px', boxShadow: '#0000002E 0px 0.5px 0px', boxSizing: 'border-box', display: 'flex', flexBasis: '0px', flexGrow: '1', height: '36px', justifyContent: 'center' }}>
                <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
                  /
                </div>
              </div>
              <div style={{ alignItems: 'center', backgroundColor: '#FFFFFF', borderRadius: '8px', boxShadow: '#0000002E 0px 0.5px 0px', boxSizing: 'border-box', display: 'flex', flexBasis: '0px', flexGrow: '1', height: '36px', justifyContent: 'center' }}>
                <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
                  |
                </div>
              </div>
              <div style={{ alignItems: 'center', backgroundColor: '#FFFFFF', borderRadius: '8px', boxShadow: '#0000002E 0px 0.5px 0px', boxSizing: 'border-box', display: 'flex', flexBasis: '0px', flexGrow: '1', height: '36px', justifyContent: 'center' }}>
                <div style={{ boxSizing: 'border-box', color: '#0B0B0C', fontFamily: '"Geist Mono", system-ui, sans-serif', fontSize: '13px', lineHeight: '16px' }}>
                  ~
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
      <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', flexShrink: '0', height: '50px', justifyContent: 'space-between', left: '0px', paddingLeft: '34px', paddingRight: '30px', position: 'absolute', top: '0px', width: '390px' }}>
        <div style={{ boxSizing: 'border-box', color: '#000000', fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: '17px', fontVariationSettings: '"wght" 600', fontWeight: 600, lineHeight: '20px' }}>
          3:41
        </div>
        <svg width="25" height="12" viewBox="0 0 25 12" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', flexShrink: 0 }}>
          <rect x="0.5" y="0.5" width="21" height="11" rx="3" fill="none" stroke="#000000" style={{ opacity: '0.4' }} />
          <rect x="2.5" y="2.5" width="16" height="7" rx="1.5" fill="#000000" />
        </svg>
      </div>
      <div style={{ bottom: '124px', boxSizing: 'border-box', left: '0px', position: 'absolute', width: '390px' }}>
        <div style={{ alignItems: 'center', boxSizing: 'border-box', display: 'flex', gap: '6px', height: '16px', justifyContent: 'center' }}>
          <div style={{ backgroundColor: '#6B6B70', borderRadius: '3px', boxSizing: 'border-box', flexShrink: 0, height: '6px', width: '10px' }} />
          <div style={{ backgroundColor: '#3D3D42', borderRadius: '3px', boxSizing: 'border-box', flexShrink: 0, height: '6px', width: '12px' }} />
          <div style={{ backgroundColor: '#C9C9CC', borderRadius: '3px', boxSizing: 'border-box', flexShrink: 0, height: '6px', width: '6px' }} />
          <div style={{ backgroundColor: '#C9C9CC', borderRadius: '3px', boxSizing: 'border-box', flexShrink: 0, height: '6px', width: '6px' }} />
        </div>
      </div>
      <div style={{ backgroundColor: '#0B0B0C1F', borderRadius: '23px', boxShadow: '#0B0B0C24 0px 0px 0px 1px', boxSizing: 'border-box', height: '46px', left: '170px', position: 'absolute', top: '430px', width: '46px' }} />
      <svg width="80" height="16" viewBox="0 0 80 16" xmlns="http://www.w3.org/2000/svg" style={{ display: 'inline-block', position: 'absolute', left: '94px', top: '486px' }}>
        <path d="M78 8H4M10 2L3 8l7 6" fill="none" stroke="#6B6B70" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </div>
  )