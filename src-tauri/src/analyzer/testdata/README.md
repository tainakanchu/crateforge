解析のゴールデンテスト (`golden_tests.rs`) 用の小さな圧縮音声 (1.5 秒の和音、ステレオ)。
コーデックのパケット経路を ffmpeg の無い環境 (CI) でも通すためのもの。期待値は保存せず、テスト内で旧実装と比べる。

生成コマンド (ffmpeg):

```sh
SRC='aevalsrc=0.3*sin(2*PI*220*t)+0.2*sin(2*PI*277.18*t)+0.15*sin(2*PI*329.63*t)*exp(-mod(t\,0.5)*8)|0.25*sin(2*PI*220*t)+0.2*sin(2*PI*329.63*t):s=44100:d=1.5'
ffmpeg -f lavfi -i "$SRC" -c:a libmp3lame -b:a 96k tone.mp3
ffmpeg -f lavfi -i "$SRC" -c:a aac -b:a 96k tone.m4a
ffmpeg -f lavfi -i "$SRC" -c:a libvorbis -q:a 3 tone.ogg
# FLAC はサイズを抑えるため 22.05kHz
ffmpeg -f lavfi -i "${SRC%:s=44100:d=1.5}:s=22050:d=1.5" -c:a flac -sample_fmt s16 tone.flac
```
