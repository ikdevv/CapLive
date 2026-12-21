//! System-audio-only capture with a Core Audio *process tap* (macOS 14.4+).
//!
//! Why not ScreenCaptureKit: it always requires the "Screen & System Audio Recording"
//! permission, i.e. screen access. A Core Audio tap uses the narrower
//! "System Audio Recording Only" permission (`kTCCServiceAudioCapture`) and cannot see the screen.
//!
//! Pipeline: global mono tap → private aggregate device → IO block on a private queue →
//! one `AVAudioPCMBuffer` per callback → `SFSpeechAudioBufferRecognitionRequest`.
//! The microphone is never opened: the aggregate device contains only the tap and the
//! output device (as clock source), no input stream.

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::{null, NonNull};
use std::sync::Arc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::AnyThread;
use objc2_avf_audio::{AVAudioCommonFormat, AVAudioFormat, AVAudioPCMBuffer};
use objc2_core_audio::{
    kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceIsStackedKey,
    kAudioAggregateDeviceMainSubDeviceKey, kAudioAggregateDeviceNameKey,
    kAudioAggregateDeviceSubDeviceListKey, kAudioAggregateDeviceTapAutoStartKey,
    kAudioAggregateDeviceTapListKey, kAudioAggregateDeviceUIDKey, kAudioDevicePropertyDeviceUID,
    kAudioHardwarePropertyDefaultSystemOutputDevice, kAudioObjectPropertyElementMain,
    kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject, kAudioSubTapDriftCompensationKey,
    kAudioSubTapUIDKey, kAudioTapPropertyFormat, AudioDeviceCreateIOProcIDWithBlock,
    AudioDeviceDestroyIOProcID, AudioDeviceIOProcID, AudioDeviceStart, AudioDeviceStop,
    AudioHardwareCreateAggregateDevice, AudioHardwareCreateProcessTap,
    AudioHardwareDestroyAggregateDevice, AudioHardwareDestroyProcessTap, AudioObjectGetPropertyData,
    AudioObjectID, AudioObjectPropertyAddress, CATapDescription, CATapMuteBehavior,
};
use objc2_core_audio_types::{AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp};
use objc2_core_foundation::{CFDictionary, CFRetained, CFString};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSUUID};

use super::diag;
use super::speech_api::Recognizer;
use crate::captions::events::{Event, EventSink};

/// How often we report whether any audio is arriving (see `Event::Signal`).
const SIGNAL_EVERY: Duration = Duration::from_secs(1);
/// Peak amplitude (0..1) above which we call it "audio present".
const SIGNAL_THRESHOLD: f32 = 1e-4;

const HINT: &str = "Allow CapLive in System Settings → Privacy & Security → Screen & System Audio \
Recording → System Audio Recording Only.";

type IoBlockFn = dyn Fn(
    NonNull<AudioTimeStamp>,
    NonNull<AudioBufferList>,
    NonNull<AudioTimeStamp>,
    NonNull<AudioBufferList>,
    NonNull<AudioTimeStamp>,
);

pub struct Capture {
    tap: AudioObjectID,
    aggregate: AudioObjectID,
    proc_id: AudioDeviceIOProcID,
    // Kept alive for as long as the IO proc can run.
    _queue: DispatchRetained<DispatchQueue>,
    _block: RcBlock<IoBlockFn>,
}

// SAFETY: plain Core Audio object ids plus a retained queue/block; only used from one
// place at a time (start worker → UI-owned session → stop worker).
unsafe impl Send for Capture {}

fn check(status: i32, what: &str) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{what} failed (Core Audio error {status}). {HINT}"))
    }
}

/// `T` must be a plain-old-data type for which all-zero bytes are valid (ints, pointers, ASBD).
fn property<T>(object: AudioObjectID, selector: u32) -> Result<T, i32> {
    let address = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    // SAFETY: see the contract above.
    let mut value: T = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<T>() as u32;
    // SAFETY: `value` is a valid, correctly sized out-buffer for this property's type.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast::<c_void>(),
        )
    };
    if status == 0 { Ok(value) } else { Err(status) }
}

fn default_output_uid() -> Result<Retained<NSString>, String> {
    let device: AudioObjectID = property(kAudioObjectSystemObject as u32, kAudioHardwarePropertyDefaultSystemOutputDevice)
        .map_err(|s| format!("No default audio output device (error {s})."))?;
    // The UID comes back as a +1 retained CFString.
    let raw: Option<NonNull<CFString>> = property(device, kAudioDevicePropertyDeviceUID)
        .map_err(|s| format!("Could not read the output device UID (error {s})."))?;
    let uid = raw.ok_or("The output device has no UID.")?;
    // SAFETY: ownership of the +1 reference is transferred to CFRetained.
    let uid = unsafe { CFRetained::from_raw(uid) };
    Ok(NSString::from_str(&uid.to_string()))
}

fn ns_object<T: objc2::Message>(object: Retained<T>) -> Retained<AnyObject> {
    // SAFETY: every Objective-C object is an AnyObject.
    unsafe { Retained::cast_unchecked(object) }
}

fn cstr_key(key: &std::ffi::CStr) -> Retained<NSString> {
    NSString::from_str(&key.to_string_lossy())
}

impl Capture {
    pub fn start(recognizer: Arc<Recognizer>, events: EventSink) -> Result<Self, String> {
        // 1. A global tap, mixed down to mono, excluding nothing. Unmuted: the user keeps hearing it.
        // SAFETY: standard Core Audio tap setup on objects we own.
        let (tap, tap_uid) = unsafe {
            let none: Retained<NSArray<NSNumber>> = NSArray::new();
            let description = CATapDescription::initMonoGlobalTapButExcludeProcesses(CATapDescription::alloc(), &none);
            description.setName(&NSString::from_str("CapLive"));
            description.setPrivate(true);
            description.setMuteBehavior(CATapMuteBehavior(0)); // CATapUnmuted
            let mut tap: AudioObjectID = 0;
            check(AudioHardwareCreateProcessTap(Some(&description), &mut tap), "Creating the system audio tap")?;
            (tap, description.UUID().UUIDString())
        };

        // From here on, undo everything already created if a later step fails.
        let mut guard = Partial { tap, aggregate: None, proc_id: None };

        // 2. The tap's native format (rate/channels); mono Float32 in practice.
        let format: AudioStreamBasicDescription = property(tap, kAudioTapPropertyFormat)
            .map_err(|s| format!("Could not read the tap format (error {s})."))?;
        let rate = format.mSampleRate;
        diag::set_format(format!(
            "{} Hz, {} ch, {}-bit, flags {:#x}",
            rate, format.mChannelsPerFrame, format.mBitsPerChannel, format.mFormatFlags
        ));
        // SAFETY: valid arguments; returns None only for unsupported formats.
        let pcm_format = unsafe {
            AVAudioFormat::initWithCommonFormat_sampleRate_channels_interleaved(
                AVAudioFormat::alloc(),
                AVAudioCommonFormat::PCMFormatFloat32,
                rate,
                1,
                false,
            )
        }
        .ok_or("The system audio format is not supported.")?;

        // 3. A private aggregate device holding the tap (plus the output device as clock source).
        let output_uid = default_output_uid()?;
        let aggregate_uid = NSUUID::new().UUIDString();
        let aggregate = unsafe {
            let yes = ns_object(NSNumber::new_bool(true));
            let no = ns_object(NSNumber::new_bool(false));

            let sub_device = NSDictionary::from_retained_objects(
                &[&*cstr_key(kAudioSubTapUIDKey)],
                &[ns_object(output_uid.clone())],
            );
            let tap_entry = NSDictionary::from_retained_objects(
                &[&*cstr_key(kAudioSubTapUIDKey), &*cstr_key(kAudioSubTapDriftCompensationKey)],
                &[ns_object(tap_uid), yes.clone()],
            );
            let sub_devices = NSArray::from_retained_slice(&[sub_device]);
            let taps = NSArray::from_retained_slice(&[tap_entry]);

            let dict = NSDictionary::from_retained_objects(
                &[
                    &*cstr_key(kAudioAggregateDeviceNameKey),
                    &*cstr_key(kAudioAggregateDeviceUIDKey),
                    &*cstr_key(kAudioAggregateDeviceMainSubDeviceKey),
                    &*cstr_key(kAudioAggregateDeviceIsPrivateKey),
                    &*cstr_key(kAudioAggregateDeviceIsStackedKey),
                    &*cstr_key(kAudioAggregateDeviceTapAutoStartKey),
                    &*cstr_key(kAudioAggregateDeviceSubDeviceListKey),
                    &*cstr_key(kAudioAggregateDeviceTapListKey),
                ],
                &[
                    ns_object(NSString::from_str("CapLive Audio")),
                    ns_object(aggregate_uid),
                    ns_object(output_uid),
                    yes.clone(),
                    no,
                    yes,
                    ns_object(sub_devices),
                    ns_object(taps),
                ],
            );
            // NSDictionary is toll-free bridged to CFDictionary.
            let cf = &*(Retained::as_ptr(&dict) as *const CFDictionary);
            let mut id: AudioObjectID = 0;
            check(AudioHardwareCreateAggregateDevice(cf, NonNull::from(&mut id)), "Creating the audio device")?;
            id
        };
        guard.aggregate = Some(aggregate);

        // 4. IO block: runs on our private queue (not the real-time thread), so allocating is fine.
        let queue = DispatchQueue::new("caplive.system-audio", None);
        let last_report = Cell::new(Instant::now());
        let peak = Cell::new(0.0f32);
        let block = RcBlock::new(
            move |_now: NonNull<AudioTimeStamp>,
                  input: NonNull<AudioBufferList>,
                  _input_time: NonNull<AudioTimeStamp>,
                  _output: NonNull<AudioBufferList>,
                  _output_time: NonNull<AudioTimeStamp>| {
                // SAFETY: Core Audio passes a valid buffer list for the duration of the call.
                let list = unsafe { input.as_ref() };
                if list.mNumberBuffers == 0 {
                    return;
                }
                let buffer = list.mBuffers[0];
                let channels = (buffer.mNumberChannels as usize).max(1);
                let total = (buffer.mDataByteSize as usize) / std::mem::size_of::<f32>();
                if total < channels || buffer.mData.is_null() {
                    return;
                }
                // SAFETY: mData points at `total` f32 samples (the tap format is Float32).
                let raw = unsafe { std::slice::from_raw_parts(buffer.mData as *const f32, total) };
                // Mono is used as-is; if the device ever hands us interleaved channels, average them.
                let mixed: Vec<f32>;
                let samples: &[f32] = if channels == 1 {
                    raw
                } else {
                    mixed = raw.chunks_exact(channels).map(|f| f.iter().sum::<f32>() / channels as f32).collect();
                    &mixed
                };
                diag::CALLBACKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                diag::FRAMES.fetch_add(samples.len() as u64, std::sync::atomic::Ordering::Relaxed);

                if let Some(pcm) = unsafe { pcm_from(&pcm_format, samples) } {
                    recognizer.append(&pcm);
                }

                let p = samples.iter().fold(peak.get(), |m, s| m.max(s.abs()));
                peak.set(p);
                if last_report.get().elapsed() >= SIGNAL_EVERY {
                    diag::PEAK_MILLI.store((p * 1000.0) as u32, std::sync::atomic::Ordering::Relaxed);
                    events(Event::Signal(p > SIGNAL_THRESHOLD));
                    peak.set(0.0);
                    last_report.set(Instant::now());
                }
            },
        );

        let mut proc_id: AudioDeviceIOProcID = None;
        // SAFETY: the block and queue outlive the IO proc (stored in `Capture`).
        unsafe {
            let raw = &*block as *const _ as *mut _;
            check(
                AudioDeviceCreateIOProcIDWithBlock(NonNull::from(&mut proc_id), aggregate, Some(&queue), raw),
                "Registering the audio callback",
            )?;
            guard.proc_id = Some(proc_id);
            check(AudioDeviceStart(aggregate, proc_id), "Starting audio capture")?;
        }

        std::mem::forget(guard); // success: ownership moves into `Capture`
        Ok(Self { tap, aggregate, proc_id, _queue: queue, _block: block })
    }

    /// Stops delivery (blocks until the callback has finished) and releases every Core Audio object.
    pub fn stop(self) {
        // SAFETY: ids/proc were created in `start` and are destroyed exactly once, in reverse order.
        unsafe {
            AudioDeviceStop(self.aggregate, self.proc_id);
            AudioDeviceDestroyIOProcID(self.aggregate, self.proc_id);
            AudioHardwareDestroyAggregateDevice(self.aggregate);
            AudioHardwareDestroyProcessTap(self.tap);
        }
    }
}

/// Cleans up a half-built capture when `Capture::start` bails out early.
struct Partial {
    tap: AudioObjectID,
    aggregate: Option<AudioObjectID>,
    proc_id: Option<AudioDeviceIOProcID>,
}

impl Drop for Partial {
    fn drop(&mut self) {
        // SAFETY: only objects that were successfully created are destroyed.
        unsafe {
            if let (Some(agg), Some(proc_id)) = (self.aggregate, self.proc_id) {
                AudioDeviceDestroyIOProcID(agg, proc_id);
            }
            if let Some(agg) = self.aggregate {
                AudioHardwareDestroyAggregateDevice(agg);
            }
            AudioHardwareDestroyProcessTap(self.tap);
        }
    }
}

/// One copy of the samples into a mono Float32 `AVAudioPCMBuffer`.
///
/// # Safety
/// Calls into AVFAudio; `samples.len()` frames are written into the buffer's channel 0.
unsafe fn pcm_from(format: &AVAudioFormat, samples: &[f32]) -> Option<Retained<AVAudioPCMBuffer>> {
    let frames = samples.len() as u32;
    let buffer = AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(AVAudioPCMBuffer::alloc(), format, frames)?;
    buffer.setFrameLength(frames);
    let channels = buffer.floatChannelData();
    if channels.is_null() {
        return None;
    }
    std::ptr::copy_nonoverlapping(samples.as_ptr(), (*channels).as_ptr(), samples.len());
    Some(buffer)
}
