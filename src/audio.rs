#[derive(Clone,Copy,Debug,PartialEq,Eq,Hash)]pub enum Cue{Break,Place,Footstep,Jump,FallDamage,WaterSplash}
#[derive(Default)]pub struct AudioBank{pub sample_rate:u32,pub clips:Vec<(Cue,Vec<i16>)>}
impl AudioBank{pub fn synthesize()->Self{let sr=22050;let clips=[(Cue::Break,150.),(Cue::Place,260.),(Cue::Footstep,90.),(Cue::Jump,440.),(Cue::FallDamage,55.),(Cue::WaterSplash,700.)].into_iter().map(|(cue,f)|{let n=(sr as f32*0.12)as usize;let pcm=(0..n).map(|i|{let t=i as f32/sr as f32;let env=(1.-i as f32/n as f32).powf(2.);let tone=(std::f32::consts::TAU*f*t).sin();let noise=(((i*1103515245+12345)>>8)&255)as f32/127.5-1.;let mix=if cue==Cue::WaterSplash{tone*0.25+noise*0.75}else{tone*0.7+noise*0.3};(mix*env*8000.)as i16}).collect();(cue,pcm)}).collect();Self{sample_rate:sr,clips}}}
#[derive(bevy::prelude::Resource,Default)]pub struct AudioState{pub muted:bool,pub events:Vec<Cue>}
impl AudioState{pub fn play(&mut self,cue:Cue){if !self.muted{self.events.push(cue)}}}
