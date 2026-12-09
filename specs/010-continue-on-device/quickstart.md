# Quickstart: owner checks for continue-on-device

Owner only, with consent, when sound is OK (agents never play audio). Both devices on the new builds
and paired (Settings → «Телефон» on the PC, Профиль → «Синхронизация с ПК» on the phone), home Wi-Fi.

1. **PC → phone, app open.** PC plays an album track from 1:30, phone app open. Press «Продолжить на телефоне» in the player bar. Phone plays the same track at ~1:30 with the album after it; PC paused, toast «Играет на <телефон>». (US1, SC-001/002)
2. **PC → phone, phone in background.** Phone playing something else, screen off. Repeat step 1. The phone switches without unlocking; the notification shows the new track. (US1-3)
3. **Mix and chip.** Start a mix on the PC, pick a chip, move to the phone; the phone shows the chip selected and keeps adding mix tracks near the end. (US1-2)
4. **Tray.** Hide the PC window to the tray, use the tray item «Продолжить на телефоне». Window stays hidden. (US1-6)
5. **Phone → PC.** Phone playing a playlist, PC Mixtape in the tray. Press «Продолжить на ПК». PC plays from the same second, window stays hidden, phone paused. (US2)
6. **Unreachable.** Close the phone app (swipe away) and wait 2 minutes: the PC button reads «Телефон не на связи…». Quit Mixtape on the PC: the phone's button press ends with «ПК не найден…» and the phone keeps playing. (US1-4, US2-2)
7. **Hint.** Pause on the PC, swipe the phone app away, open it after a minute: «Играло на ПК — продолжить?»; press it → plays from the paused second. ✕ on a second try → doesn't return until a new pause. (US3)
8. **Left home.** PC playing, walk out of Wi-Fi, open the phone app: hint with the estimated position; accept → plays on mobile data. (US3-5)
9. **Versions.** Previous phone APK with the new PC (and the reverse): stats sync still reports «Синхронизировано: только что»; the new side's button reads «Обновите Mixtape на …». (US4, SC-004)
10. **Battery.** One hour of playback on the phone with the screen off and the live connection up; Android battery stats for Mixtape ≤ 1%/h above a run without pairing. (SC-006)

Record results under «Live results» here, as in specs 004.
