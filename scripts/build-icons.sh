#!/usr/bin/env bash
# 由三张 SVG 主图重新生成这个独立应用中的全部图标资源：
#   assets/whale-icon.svg        → 大小 ≥ 128（保留完整眼睛细节：光晕、星光、射线）
#   assets/whale-icon-small.svg  → 大小 ≤ 96（含运行期窗口图标）以及管理面板标志
#                                 （夸张的眼睛，否则细节将落在亚像素尺度）
#   assets/whale-head.svg        → Windows 通知区域（托盘）图标
#                                 （整条鲸鱼 + 放大的红眼，透明底 + 按档栅格白描边）
#
# 产物：
#   src-tauri/icons/{32x32,128x128,128x128@2x,icon}.png, icon.ico, icon.icns
#   src-tauri/icons/{window-light,window-dark}.png（运行期窗口图标，Windows）
#   src-tauri/icons/icon-dark.png                 （macOS Dock 深色档）
#   src-tauri/icons/tray-{dark,light}-{16,20,24,32,40,48}.png
#   assets/whale-icon-512.png
#   ui/public/whale-icon.png           （由 SMALL 主图以 128 渲染；明暗两套主题共用）
#
# 眼睛射线一律使用 <polygon> 而非 <path>，因此宽泛的 CSS 路径规则无法
# 将其漂白。需要 rsvg-convert、ImageMagick (magick) 以及 macOS iconutil。
#
# 小尺寸（≤96）先在 16× 超采样画布上渲染 SVG，再用 LanczosSharp 缩放。
# rsvg-convert（cairo）在 16/24/32/48/64 直接对 radialGradient 缩放时，
# 会把亚像素细节（白色高光点、闪光射线）压成一块粉色色斑。超采样能保留
# 这些边缘，LanczosSharp 则提供接近图标风格的清晰缩放，避免普通 Lanczos
# 的柔和模糊。
set -euo pipefail
cd "$(dirname "$0")/.."

ICONS=src-tauri/icons
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

# 大尺寸：直接用 rsvg-convert —— 无需缩放，cairo 对它们处理得很好，
# 输出即是 retina/主资源的真实来源。
for s in 128 256 512 1024; do
  rsvg-convert -w "$s" -h "$s" assets/whale-icon.svg -o "$TMP/master-$s.png"
done

# 小尺寸：在干净画布上以 16× 渲染，再用 LanczosSharp 缩放。
# 选择 16× 是因为 SVG viewBox 为 50，1024/16 = 64 远低于 rsvg-convert 的
# 数值上限，同时超采样开销可以忽略（约 1 MP × 6 帧）。
SUPER=1024
rsvg-convert -w "$SUPER" -h "$SUPER" assets/whale-icon-small.svg -o "$TMP/small-super.png"
# 96 只给运行期窗口图标（Windows 的 set_icon 只收一张位图）。
for s in 16 24 32 48 64 96; do
  magick "$TMP/small-super.png" -filter LanczosSharp -resize "${s}x${s}" \
    -define png:color-type=6 "$TMP/small-$s.png"
done

# 为桌面打包版本盖上白色圆角底板。托盘图标里"浅色任务栏"那一套也走这里，
# 因此函数定义必须在生成托盘帧之前。
# 所有最终进入 icon.ico / icon.icns / icon.png 的帧都经过这一步，
# 让图标读作 OS 风格的圆角底板：macOS Dock 自身不应用任何遮罩或背景
# —— 完全透明的图标会以裸剪影漂浮，把拐角拍平成白色则会读作硬方块。
# 底板遵循 Apple 的 macOS 图标网格：可见的圆角矩形占据画布的
# 824/1024（≈80%），居中放置，周围留白透明 —— 铺满整张画布的底板
# 会比其他 Dock 图标显著偏大。圆角半径为画布的 18%（约为底板的 22.4%，
# 即 Big Sur squircle 的比例）；鲸鱼默认占底板的 90%（约为画布的 72%）。
# 2026-11-30 用户要求从 75 放大：Windows 任务栏 / 启动器里鲸鱼比相邻应用
# 小将近一半，底板网格与圆角不动，只把鲸鱼在底板里放大。
# 面板品牌标志（`ui/public/whale-icon.png`）
# 保持完全透明，便于叠在深色管理表面上。输出保持 RGBA
# （png:color-type=6）：tauri::generate_context! 在编译期拒绝 RGB PNG。
#
# `inset_pct` 是鲸鱼相对**底板**的百分比（母版自身的留白也算在里面）：桌面
# 母版里鲸鱼墨迹是画布的 97.6%，所以 90 落成"鲸鱼占底板 ≈88%"。托盘母版自带
# 88% 内缩（鲸鱼墨迹宽约画布的 85%），浅色托盘帧传 101% 才与深色帧的深色墨迹
# 等大（同尺寸下实测同一包围盒）。101 > 100 表示
# 母版画布比底板略大，墨水仍在底板内，多出的透明边在合成时按底板裁掉。
# 第五个参数是底板颜色（默认白）。运行期深色图标传 '#222b34'：鲸体由 sed 换成
# 白色、鲸腹/嘴斑仍是洞，透出深色底板。第六个参数是底板占画布的比例（默认
# 824/1024，bundle 用）；运行期窗口图标和浅色托盘帧传 1024：任务栏按钮 /
# 通知区域槽位只有 16–48px，824 那圈留白会让鲸鱼比邻图标小一圈。
# 衬底/画布都显式标 TrueColorAlpha：`xc:white` 是灰度图，灰度会把合成结果整体
# 拉成灰度，红眼会静默变成灰点。
plate_rounded() {
  local src="$1" size="$2" dst="$3" inset_pct="${4:-90}" plate_color="${5:-white}"
  local tile_pct="${6:-824}"
  local tile=$(( size * tile_pct / 1024 ))
  local radius=$(( size * 18 / 100 ))
  local inset=$(( tile * inset_pct / 100 ))
  magick -size "${tile}x${tile}" xc:none \
    -fill "$plate_color" -draw "roundrectangle 0,0 $((tile - 1)),$((tile - 1)) ${radius},${radius}" \
    \( "$src" -resize "${inset}x${inset}" \) \
    -gravity center -compose Over -composite \
    -background none -gravity center -extent "${size}x${size}" \
    -type TrueColorAlpha -depth 8 -define png:color-type=6 \
    "$dst"
}

# 托盘图标：整条鲸鱼 + 放大红眼的专用主图（assets/whale-head.svg），两套帧对应
# 两种任务栏主题——通知区域的底色不归我们管，随"Windows 模式"在浅色（约
# #F3F3F3）与深色（约 #202020）之间切，一套素材同时伺候两种底色必然各丢一半：
#   tray-light-*.png  浅色任务栏：满画布白色圆角套板（不再沿用桌面图标的 824
#                     留白）；浅色下白底的边缘几乎不可见，读作我们自己的应用图标。
#   tray-dark-*.png   深色任务栏：透明底 + 白描边；白底瓦片在深色任务栏上是一块
#                     刺眼的白方块，读作"徽标"而不是系统图标。
# 16/20/24/32 对应 100/125/150/200% 显示缩放，由 tray.rs 按 SM_CXSMICON 在运行时
# 选帧；40/48 留作更高 DPI 的余量。
#
# 深色那套的白描边必须在**目标尺寸**上做，不能在 SVG 里用矢量描边：矢量描边的
# 外侧宽度随帧尺寸一起缩小，16px 档只剩 0.45px，渲染出来是不连续的半透明点
# （实测 alpha 40–59/255，中间还夹一个全透明像素），"深色任务栏下靠白边认轮廓"
# 的设计意图在最小档反而失效。这里对每档的 alpha 做 1px/档的形态学膨胀再叠原图：
# 每档都是实打实的整数像素白边，也不会把鲸腹的白色一起加粗。
tray_frame_dark() {
  local src="$1" size="$2" dst="$3"
  local ring=$(( (size + 8) / 16 ))
  [ "$ring" -lt 1 ] && ring=1
  # 衬底必须显式标成 TrueColorAlpha：`xc:white` 是 Bilevel/灰度图，灰度衬底会把
  # 整个合成结果拉成灰度——红眼（#e01214）会静默变成灰点，肉眼在 16px 上只看到
  # 一个白点，很难归因。两处 `-type TrueColorAlpha` 都是防这个。
  magick -size "${size}x${size}" xc:white \
    \( "$src" -alpha extract -threshold 50% -morphology Dilate Disk:"$ring" \) \
    -alpha off -compose CopyOpacity -composite \
    -type TrueColorAlpha \
    "$src" -compose Over -composite \
    -type TrueColorAlpha -depth 8 -define png:color-type=6 "$dst"
}

rsvg-convert -w "$SUPER" -h "$SUPER" assets/whale-head.svg -o "$TMP/head-super.png"
# 浅色帧的底板传满画布 1024：通知区域只有槽位大小，824 留白会让鲸鱼比邻图标小一圈。
for s in 16 20 24 32 40 48; do
  magick "$TMP/head-super.png" -filter LanczosSharp -resize "${s}x${s}" \
    -define png:color-type=6 "$TMP/head-$s.png"
  tray_frame_dark "$TMP/head-$s.png" "$s" "$TMP/tray-dark-$s.png"
  plate_rounded "$TMP/head-$s.png" "$s" "$TMP/tray-light-$s.png" 101 white 1024
done

# ui/public/whale-icon.png 仍由 SMALL 主图以 128 渲染：面板把它绘制在
# 60 CSS px 上，因此 SMALL 主图的几何更合适；但我们依旧做超采样，以避免
# 白色高光点和闪光射线被 cairo 模糊。
magick "$TMP/small-super.png" -filter LanczosSharp -resize 128x128 \
  -define png:color-type=6 "$TMP/small-128.png"

# 为桌面打包版本盖上白色圆角底板。
for s in 16 24 32 48 64; do
  plate_rounded "$TMP/small-$s.png" "$s" "$TMP/small-$s-plate.png"
done
for s in 128 256 512 1024; do
  plate_rounded "$TMP/master-$s.png" "$s" "$TMP/master-$s-plate.png"
done

# 桌面位图 —— 剪影下方放置圆角白底板。
cp "$TMP/small-32-plate.png"  "$ICONS/32x32.png"
cp "$TMP/master-128-plate.png" "$ICONS/128x128.png"
cp "$TMP/master-256-plate.png" "$ICONS/128x128@2x.png"
cp "$TMP/master-512-plate.png" "$ICONS/icon.png"
cp "$TMP/master-512-plate.png" assets/whale-icon-512.png
cp "$TMP/small-128.png" ui/public/whale-icon.png

# 运行期窗口 / Dock 图标：浅色档沿用白瓦片，深色档换成深色底板 + 白鲸。
# 鲸体是母版里唯一的 fill="#000"，换成白色后鲸腹/嘴斑仍是洞（透出底板）。
# 窗口图标 96px：24/32/48 都是它的整除数，100–200% 缩放下由系统缩放；
# Dock 那枚与 icon.png 同用 512 底板，切档时几何不变。
sed 's/fill="#000"/fill="#fff"/' assets/whale-icon-small.svg > "$TMP/whale-dark-small.svg"
sed 's/fill="#000"/fill="#fff"/' assets/whale-icon.svg > "$TMP/whale-dark.svg"
rsvg-convert -w "$SUPER" -h "$SUPER" "$TMP/whale-dark-small.svg" -o "$TMP/dark-small-super.png"
rsvg-convert -w 512 -h 512 "$TMP/whale-dark.svg" -o "$TMP/dark-master-512.png"
magick "$TMP/dark-small-super.png" -filter LanczosSharp -resize 96x96 \
  -define png:color-type=6 "$TMP/dark-small-96.png"
# 窗口图标走满画布（1024）+ 鲸鱼 100%：任务栏按钮只有 ~32px，bundle 的 824
# 留白会让鲸鱼比邻图标小一圈。直接拿 1024 超采样图缩放，别再经 96px 二次放大。
plate_rounded "$TMP/small-super.png" 96 "$ICONS/window-light.png" 100 white 1024
plate_rounded "$TMP/dark-small-super.png" 96 "$ICONS/window-dark.png" 100 '#222b34' 1024
plate_rounded "$TMP/dark-master-512.png" 512 "$ICONS/icon-dark.png" 90 '#222b34'

# 这里曾经还出一张 ui/public/whale-mark.png（同一张 128 渲染，黑色鲸身染成
# #4a91ff、眼窝抠成透明），供 theme.css 的 `html.dark .brand img` 换图用——设计稿
# 暗色那张侧栏标画的是品牌蓝。2026-10-10 用户 12:44 明确否掉：「这里的 logo 应该
# 是我们设计的红眼黑鲸的品牌 logo」。**品牌标认的是我们自己的图形，不是稿子上的
# 配色**，所以这枚产物连同那条换图规则一起删了，管理面板在明暗两套主题下都用
# `ui/public/whale-icon.png`。要改品牌标就改 `assets/whale-icon-small.svg` 母版，
# 不要在这里派生第二张同源图。

# Windows 通知区域（托盘）图标：由 whale-head.svg 渲染的两套透明/套板 PNG。
# 十二档都由 src-tauri/src/tray.rs 经 include_image! 在编译期解码成 RGBA，
# 运行时按任务栏主题选一套、按 SM_CXSMICON 选不小于槽位边长的最小一档。
for s in 16 20 24 32 40 48; do
  cp "$TMP/tray-dark-$s.png" "$ICONS/tray-dark-$s.png"
  cp "$TMP/tray-light-$s.png" "$ICONS/tray-light-$s.png"
done

# macOS menu bar 图标：**模板图**（black + alpha），只出 22 与 44 两档。
#
# 模板图是 macOS menu bar 唯一正确的形态：系统按当前菜单栏明暗自动反色，
# 我们不需要（也拿不到）主题变化事件——托盘那套「监听注册表换帧」的逻辑在
# macOS 上根本无处施展。红眼这一处彩色细节会随模板化丢失，menu bar 图标因此
# 只有鲸鱼剪影；菜单栏位高仅 22pt，彩色细节在那里本就读不出来。
#
# 尺寸 22/44 对应 1x/2x，够用且不需要按 DPI 运行时重选（menu bar 不接受
# 多倍图外的任意尺寸，系统会自行缩放我们给的那一档）。
for s in 22 44; do
  magick "$TMP/head-$s.png" \
    \( "$TMP/head-$s.png" -alpha extract -threshold 50% \) \
    -alpha off -compose CopyOpacity -composite \
    -fill black -colorize 100 \
    -type TrueColorAlpha -depth 8 -define png:color-type=6 \
    "$ICONS/menubar-$s.png"
done

# Windows .ico：与运行期窗口图标同一套满画布几何（底板铺满画布、鲸鱼 100%），
# 而不是 bundle 那套 824 套板。Windows 对**已固定**的任务栏按钮画的是固定快捷
# 方式的图标——也就是 exe 里这张 .ico——而不是窗口运行时 set_icon 设的位图；
# 两边几何不同时，固定入口会比未固定的窗口小一圈（2026-12-02 实机：两个进
# 程的 ICON_BIG 逐像素相同，任务栏却一边 28px、一边 36px 底板，比值正好是
# 824/1024）。macOS 的 .icns / icon.png 不受影响，仍走 Apple 的 824 网格。
for s in 16 24 32 48 64; do
  plate_rounded "$TMP/small-$s.png" "$s" "$TMP/ico-$s.png" 100 white 1024
done
plate_rounded "$TMP/master-256.png" 256 "$TMP/ico-256.png" 100 white 1024
magick "$TMP/ico-32.png" "$TMP/ico-16.png" "$TMP/ico-24.png" \
  "$TMP/ico-48.png" "$TMP/ico-64.png" "$TMP/ico-256.png" \
  "$ICONS/icon.ico"

# macOS .icns 通过 iconset 生成；retina @2x 帧复用上一档尺寸。
ICONSET="$TMP/whale.iconset"
mkdir "$ICONSET"
cp "$TMP/small-16-plate.png"   "$ICONSET/icon_16x16.png"
cp "$TMP/small-32-plate.png"   "$ICONSET/icon_16x16@2x.png"
cp "$TMP/small-32-plate.png"   "$ICONSET/icon_32x32.png"
cp "$TMP/small-64-plate.png"   "$ICONSET/icon_32x32@2x.png"
cp "$TMP/master-128-plate.png" "$ICONSET/icon_128x128.png"
cp "$TMP/master-256-plate.png" "$ICONSET/icon_128x128@2x.png"
cp "$TMP/master-256-plate.png" "$ICONSET/icon_256x256.png"
cp "$TMP/master-512-plate.png" "$ICONSET/icon_256x256@2x.png"
cp "$TMP/master-512-plate.png" "$ICONSET/icon_512x512.png"
cp "$TMP/master-1024-plate.png" "$ICONSET/icon_512x512@2x.png"
iconutil -c icns "$ICONSET" -o "$ICONS/icon.icns"
