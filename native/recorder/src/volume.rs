use anyhow::{ensure, Result};
use windows::Win32::{
    Media::Audio::{Endpoints::IAudioEndpointVolume, ENDPOINT_HARDWARE_SUPPORT_VOLUME},
    System::Com::CLSCTX_ALL,
};

pub struct Compensation {
    endpoint: IAudioEndpointVolume,
    hardware_volume: bool,
}

impl Compensation {
    pub fn new(device_id: &str) -> Result<Self> {
        let device = wasapi::DeviceEnumerator::new()?.get_device(device_id)?;
        let endpoint: IAudioEndpointVolume = unsafe { device.as_immdevice().Activate(CLSCTX_ALL, None)? };
        let hardware_volume = unsafe { endpoint.QueryHardwareSupport()? } & ENDPOINT_HARDWARE_SUPPORT_VOLUME != 0;
        Ok(Self { endpoint, hardware_volume })
    }

    pub fn apply(&self, bytes: &mut [u8]) -> Result<()> {
        if self.hardware_volume { return Ok(()); }
        // shortcut: sample gain per packet; use timestamped volume events if transition accuracy is needed.
        let muted = unsafe { self.endpoint.GetMute()?.as_bool() };
        let scalar = unsafe { self.endpoint.GetMasterVolumeLevelScalar()? };
        // Zero/mute cannot be inverted; some drivers instead return an unattenuated signal here.
        if muted || scalar <= 0.0 { return Ok(()); }
        let db = unsafe { self.endpoint.GetMasterVolumeLevel()? };
        amplify(bytes, db)
    }
}

fn amplify(bytes: &mut [u8], db: f32) -> Result<()> {
    ensure!(db.is_finite(), "Invalid endpoint volume");
    let gain = 10.0f32.powf((-db).max(0.0) / 20.0);
    ensure!(gain.is_finite(), "Invalid endpoint volume gain");
    for sample in bytes.chunks_exact_mut(4) {
        let value = f32::from_le_bytes(sample.try_into().unwrap());
        sample.copy_from_slice(&(value * gain).clamp(-1.0, 1.0).to_le_bytes());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn reverses_decibel_attenuation_without_exceeding_full_scale() {
        let mut bytes: Vec<_> = [0.05f32, -0.1, 0.0, 0.7, -0.7].into_iter().flat_map(f32::to_le_bytes).collect();
        super::amplify(&mut bytes, -20.0).unwrap();
        let samples: Vec<_> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        assert_eq!(samples, [0.5, -1.0, 0.0, 1.0, -1.0]);
        assert!(super::amplify(&mut bytes, f32::NAN).is_err());
        assert!(super::amplify(&mut bytes, f32::NEG_INFINITY).is_err());
        super::amplify(&mut bytes, 0.0).unwrap();
        assert_eq!(samples, bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect::<Vec<_>>());
    }
}
