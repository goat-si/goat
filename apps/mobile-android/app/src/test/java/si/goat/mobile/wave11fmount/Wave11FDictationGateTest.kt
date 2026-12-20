package si.goat.mobile.wave11fmount

import org.junit.After
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.liveview.overlay.Wave11FServices
import si.goat.mobile.features.liveview.overlay.Wave11FShowcase
import si.goat.mobile.preview.liveview.previewWave11FServices
import si.goat.mobile.features.liveview.overlay.wave11fDictationTranscriber

/**
 * N13-201: RN Android has no transcriber (native/voiceTranscription.ts:3-12), counts voice as available only with a
 * local transcriber or in showcase mode (VoiceAvailabilityObserver.tsx:38), and shows dictation only in its showcase
 * capture (VoiceInputProvider.tsx:51-56, mobilePreviewDemo.ts:284-335). Native offers dictation only to the render and
 * showcase harness, never to a live client or the interactive demo.
 */
class Wave11FDictationGateTest {
    @After fun reset() { Wave11FShowcase.dictation = false }

    @Test
    fun aLiveClientWithEveryOther11FServiceBoundOffersNoDictation() {
        // Every Wave 11F service bound, including a working transcriber, served to a non-preview client.
        Wave11FShowcase.dictation = true
        val bound = previewWave11FServices()
        assertNotNull(bound.remoteBrowserSource)
        assertNotNull(bound.devicePreviewSource)
        assertNotNull(bound.thread?.historySearch)
        assertNotNull(bound.thread?.voiceTranscriber)
        assertNull(wave11fDictationTranscriber(UnboundGoatCoreClient(), bound))
        Wave11FShowcase.dictation = false
        assertNull(wave11fDictationTranscriber(UnboundGoatCoreClient(), bound))
        assertNull(wave11fDictationTranscriber(UnboundGoatCoreClient(), Wave11FServices.None))
    }

    @Test
    fun theInteractiveDemoOffersNoDictationWithoutTheShowcaseSwitch() {
        val demo = PreviewGoatCoreClient()
        val services = previewWave11FServices()
        assertNull("the demo's services carry no transcriber", services.thread?.voiceTranscriber)
        assertNull(wave11fDictationTranscriber(demo, services))

        Wave11FShowcase.dictation = true
        assertNotNull("the showcase harness draws dictation", wave11fDictationTranscriber(demo, services))
    }
}
