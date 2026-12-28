//! Stream shutdown and emergency-stop orchestration for [`CommandEngine`].

use super::*;

impl CommandEngine {
    pub async fn stop_streams(&self, device_id: Option<&str>) -> Result<usize, PhoneError> {
        let targets: Vec<(String, Arc<dyn PhoneDriver>)> = {
            let state = self.state.lock().await;
            if let Some(id) = device_id {
                let s = state
                    .sessions
                    .get(id)
                    .ok_or_else(|| PhoneError::DeviceNotFound(id.to_owned()))?;
                vec![(id.to_owned(), Arc::clone(&s.driver))]
            } else {
                state
                    .sessions
                    .iter()
                    .map(|(id, s)| (id.clone(), Arc::clone(&s.driver)))
                    .collect()
            }
        };
        let mut stopped = 0usize;
        for (id, drv) in targets {
            drv.stop_streams(&id).await?;
            stopped += 1;
        }
        Ok(stopped)
    }

    /// Scoped emergency stop for a single `device_id` (SIM-13): pauses and bumps `control_epoch`
    /// only on `device_id`, raises only that device's privacy curtain, and releases HID/streams
    /// solely for `device_id` without disturbing unrelated devices.
    pub async fn emergency_stop_device_report(&self, device_id: &str) -> EmergencyStopReport {
        let started = Instant::now();
        let (stopped_devices, target) = {
            let mut state = self.state.lock().await;
            self.privacy_curtain.count_stop(Some(device_id));
            self.privacy_curtain.set_device_curtain(device_id, true);
            if let Some(session) = state.sessions.get_mut(device_id) {
                session.emergency_stopped = true;
                let debt = session.release.owe();
                let release = Arc::clone(&session.release);
                let driver = Arc::clone(&session.driver);
                if state.locks.pause(device_id).is_ok() {
                    self.note_device_paused(device_id, true);
                }
                state.sync_fence(device_id);
                driver.emergency_stopped(device_id);
                (1usize, Some((driver, release, debt)))
            } else {
                if state.locks.pause(device_id).is_ok() {
                    self.note_device_paused(device_id, true);
                }
                (0usize, None)
            }
        };

        let mut errors = Vec::new();
        if let Some((driver, release, debt)) = target {
            let (hid_res, stream_res) = tokio::join!(
                tokio::time::timeout(
                    ESTOP_OP_TIMEOUT,
                    release.settle(Arc::clone(&driver), device_id, debt)
                ),
                tokio::time::timeout(ESTOP_OP_TIMEOUT, driver.stop_streams(device_id)),
            );
            if let Ok(Err(e)) = hid_res {
                errors.push(EmergencyStopDeviceError {
                    device_id: device_id.to_owned(),
                    error: format!("release_hid: {e}"),
                });
            } else if hid_res.is_err() {
                errors.push(EmergencyStopDeviceError {
                    device_id: device_id.to_owned(),
                    error: "release_hid timed out".to_owned(),
                });
            }
            if let Ok(Err(e)) = stream_res {
                errors.push(EmergencyStopDeviceError {
                    device_id: device_id.to_owned(),
                    error: format!("stop_streams: {e}"),
                });
            } else if stream_res.is_err() {
                errors.push(EmergencyStopDeviceError {
                    device_id: device_id.to_owned(),
                    error: "stop_streams timed out".to_owned(),
                });
            }
        }
        EmergencyStopReport {
            stopped_devices,
            elapsed_ms: started.elapsed().as_millis() as u64,
            privacy_curtain_active: self.privacy_curtain.is_active(device_id),
            errors,
        }
    }

    pub async fn emergency_stop_all_report(&self) -> EmergencyStopReport {
        let started = Instant::now();
        let (stopped_devices, targets) = {
            let mut state = self.state.lock().await;
            state.emergency_stopped = true;
            self.privacy_curtain.count_stop(None);
            for (id, session) in state.sessions.iter_mut() {
                session.emergency_stopped = true;
                session.release.owe();
                self.privacy_curtain.set_device_curtain(id, true);
                self.note_device_paused(id, true);
            }
            self.privacy_curtain.set_global_curtain(true);
            let stopped_devices = state.locks.emergency_stop_all();
            state.sync_all_fences();
            for (id, session) in &state.sessions {
                session.driver.emergency_stopped(id);
            }
            for id in state.locks.device_ids() {
                if state.locks.get(&id).is_some_and(|l| l.paused) {
                    self.note_device_paused(&id, true);
                }
            }
            let targets: Vec<_> = state
                .sessions
                .iter()
                .map(|(id, s)| {
                    (
                        id.clone(),
                        Arc::clone(&s.driver),
                        Arc::clone(&s.release),
                        s.release.asked(),
                    )
                })
                .collect();
            (stopped_devices, targets)
        };

        let mut join_set: JoinSet<(String, Vec<String>)> = JoinSet::new();
        for (dev_id, driver, release, debt) in targets {
            join_set.spawn(async move {
                let (hid_res, stream_res) = tokio::join!(
                    tokio::time::timeout(
                        ESTOP_OP_TIMEOUT,
                        release.settle(Arc::clone(&driver), &dev_id, debt)
                    ),
                    tokio::time::timeout(ESTOP_OP_TIMEOUT, driver.stop_streams(&dev_id)),
                );
                let mut errs = Vec::new();
                if let Ok(Err(e)) = hid_res {
                    errs.push(format!("release_hid: {e}"));
                } else if hid_res.is_err() {
                    errs.push("release_hid timed out".to_owned());
                }
                if let Ok(Err(e)) = stream_res {
                    errs.push(format!("stop_streams: {e}"));
                } else if stream_res.is_err() {
                    errs.push("stop_streams timed out".to_owned());
                }
                (dev_id, errs)
            });
        }
        let mut errors = Vec::new();
        while let Some(joined) = join_set.join_next().await {
            if let Ok((dev_id, errs)) = joined {
                for error in errs {
                    errors.push(EmergencyStopDeviceError {
                        device_id: dev_id.clone(),
                        error,
                    });
                }
            }
        }
        EmergencyStopReport {
            stopped_devices,
            elapsed_ms: started.elapsed().as_millis() as u64,
            privacy_curtain_active: self.privacy_curtain.is_global_curtain(),
            errors,
        }
    }
}
