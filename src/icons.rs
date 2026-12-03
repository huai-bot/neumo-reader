use windows_numerics::Vector2 as D2D_POINT_2F;

use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN,
    D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Brush, ID2D1Factory, ID2D1GeometrySink, ID2D1RenderTarget, ID2D1StrokeStyle,
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE,
    D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Sidebar,
    Open,
    Settings,
    Search,
    ChevronUp,
    ChevronDown,
    Edit,
    Save,
    Underline,
    Highlight,
    Note,
    Trash,
    Copy,
    Minus,
    Plus,
    Close,
    WinMin,
    WinMax,
    WinRestore,
    Check,
}

#[inline]
fn pt(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { X: x, Y: y }
}

pub fn create_round_stroke(factory: &ID2D1Factory) -> Option<ID2D1StrokeStyle> {
    let props = D2D1_STROKE_STYLE_PROPERTIES {
        startCap: D2D1_CAP_STYLE_ROUND,
        endCap: D2D1_CAP_STYLE_ROUND,
        dashCap: D2D1_CAP_STYLE_ROUND,
        lineJoin: D2D1_LINE_JOIN_ROUND,
        miterLimit: 4.0,
        ..Default::default()
    };
    unsafe { factory.CreateStrokeStyle(&props, None).ok() }
}

/// 在 (cx, cy) 中心绘制 24x24 规范坐标系的矢量图标，线宽 1.8（随尺寸等比缩放）
pub fn draw_icon(
    rt: &ID2D1RenderTarget,
    factory: &ID2D1Factory,
    stroke_style: Option<&ID2D1StrokeStyle>,
    icon: Icon,
    cx: f32,
    cy: f32,
    size: f32,
    brush: &ID2D1Brush,
) {
    let scale = size / 24.0;
    let ox = cx - size * 0.5;
    let oy = cy - size * 0.5;
    let sw = 1.8 * scale;

    let m = |x: f32, y: f32| -> D2D_POINT_2F { pt(ox + x * scale, oy + y * scale) };
    let line = |x1: f32, y1: f32, x2: f32, y2: f32| unsafe {
        rt.DrawLine(m(x1, y1), m(x2, y2), brush, sw, stroke_style);
    };
    let rrect = |x: f32, y: f32, w: f32, h: f32, r: f32| unsafe {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: ox + x * scale,
                top: oy + y * scale,
                right: ox + (x + w) * scale,
                bottom: oy + (y + h) * scale,
            },
            radiusX: r * scale,
            radiusY: r * scale,
        };
        rt.DrawRoundedRectangle(&rr, brush, sw, stroke_style);
    };
    let circle = |x: f32, y: f32, r: f32| unsafe {
        let el = D2D1_ELLIPSE {
            point: m(x, y),
            radiusX: r * scale,
            radiusY: r * scale,
        };
        rt.DrawEllipse(&el, brush, sw, stroke_style);
    };
    let draw_path = |build: &dyn Fn(&ID2D1GeometrySink)| unsafe {
        if let Ok(path) = factory.CreatePathGeometry() {
            if let Ok(sink) = path.Open() {
                build(&sink);
                let _ = sink.Close();
                rt.DrawGeometry(&path, brush, sw, stroke_style);
            }
        }
    };

    // 保存原矩阵以便安全绘制

    match icon {
        Icon::Sidebar => {
            rrect(3.5, 4.5, 17.0, 15.0, 3.5);
            line(9.5, 4.5, 9.5, 19.5);
            line(6.0, 8.5, 7.0, 8.5);
            line(6.0, 11.5, 7.0, 11.5);
        }
        Icon::Open => {
            draw_path(&|s| unsafe {
                // M3.5 8 V6.5 a2 2 0 0 1 2-2 h3.6 l2 2 h7.4 a2 2 0 0 1 2 2 V9
                s.BeginFigure(m(3.5, 8.0), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(3.5, 6.5));
                s.AddArc(&D2D1_ARC_SEGMENT {
                    point: m(5.5, 4.5),
                    size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                        width: 2.0 * scale,
                        height: 2.0 * scale,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                s.AddLine(m(9.1, 4.5));
                s.AddLine(m(11.1, 6.5));
                s.AddLine(m(18.5, 6.5));
                s.AddArc(&D2D1_ARC_SEGMENT {
                    point: m(20.5, 8.5),
                    size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                        width: 2.0 * scale,
                        height: 2.0 * scale,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                s.AddLine(m(20.5, 9.5));
                s.EndFigure(D2D1_FIGURE_END_OPEN);

                // Folder front flap
                s.BeginFigure(m(3.2, 10.5), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(20.8, 10.5));
                s.AddLine(m(19.0, 18.8));
                s.AddLine(m(5.0, 18.8));
                s.EndFigure(D2D1_FIGURE_END_CLOSED);
            });
        }
        Icon::Settings => {
            circle(12.0, 12.0, 3.0);
            line(12.0, 3.2, 12.0, 5.4);
            line(12.0, 18.6, 12.0, 20.8);
            line(3.2, 12.0, 5.4, 12.0);
            line(18.6, 12.0, 20.8, 12.0);
            line(5.8, 5.8, 7.3, 7.3);
            line(16.7, 16.7, 18.2, 18.2);
            line(5.8, 18.2, 7.3, 16.7);
            line(16.7, 7.3, 18.2, 5.8);
        }
        Icon::Search => {
            circle(10.5, 10.5, 6.5);
            line(15.5, 15.5, 20.0, 20.0);
        }
        Icon::ChevronUp => {
            draw_path(&|s| unsafe {
                s.BeginFigure(m(6.0, 15.0), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(12.0, 9.0));
                s.AddLine(m(18.0, 15.0));
                s.EndFigure(D2D1_FIGURE_END_OPEN);
            });
        }
        Icon::ChevronDown => {
            draw_path(&|s| unsafe {
                s.BeginFigure(m(6.0, 9.0), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(12.0, 15.0));
                s.AddLine(m(18.0, 9.0));
                s.EndFigure(D2D1_FIGURE_END_OPEN);
            });
        }
        Icon::Edit => {
            draw_path(&|s| unsafe {
                s.BeginFigure(m(4.0, 20.0), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(8.8, 18.9));
                s.AddLine(m(19.6, 8.1));
                s.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: m(20.6, 7.1),
                    point2: m(20.6, 5.4),
                    point3: m(19.6, 4.4),
                });
                s.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: m(18.6, 3.4),
                    point2: m(16.9, 3.4),
                    point3: m(15.9, 4.4),
                });
                s.AddLine(m(5.1, 15.2));
                s.EndFigure(D2D1_FIGURE_END_CLOSED);
            });
            line(14.5, 5.8, 18.2, 9.5);
        }
        Icon::Save => {
            draw_path(&|s| unsafe {
                s.BeginFigure(m(4.5, 4.5), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(16.5, 4.5));
                s.AddLine(m(19.5, 7.5));
                s.AddLine(m(19.5, 19.5));
                s.AddLine(m(4.5, 19.5));
                s.EndFigure(D2D1_FIGURE_END_CLOSED);

                s.BeginFigure(m(8.0, 4.5), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(8.0, 9.5));
                s.AddLine(m(15.5, 9.5));
                s.AddLine(m(15.5, 4.5));
                s.EndFigure(D2D1_FIGURE_END_OPEN);

                s.BeginFigure(m(8.0, 19.5), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(8.0, 13.5));
                s.AddLine(m(16.0, 13.5));
                s.AddLine(m(16.0, 19.5));
                s.EndFigure(D2D1_FIGURE_END_OPEN);
            });
        }
        Icon::Underline => {
            draw_path(&|s| unsafe {
                s.BeginFigure(m(7.0, 4.0), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(7.0, 10.0));
                s.AddArc(&D2D1_ARC_SEGMENT {
                    point: m(17.0, 10.0),
                    size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                        width: 5.0 * scale,
                        height: 5.0 * scale,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_LARGE,
                });
                s.AddLine(m(17.0, 4.0));
                s.EndFigure(D2D1_FIGURE_END_OPEN);
            });
            line(4.5, 20.0, 19.5, 20.0);
        }
        Icon::Highlight => {
            draw_path(&|s| unsafe {
                s.BeginFigure(m(7.0, 13.0), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(15.5, 4.0));
                s.AddLine(m(20.0, 8.5));
                s.AddLine(m(11.0, 17.0));
                s.EndFigure(D2D1_FIGURE_END_CLOSED);

                s.BeginFigure(m(8.3, 14.5), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(4.8, 18.1));
                s.AddLine(m(6.4, 19.5));
                s.AddLine(m(10.0, 16.0));
                s.EndFigure(D2D1_FIGURE_END_OPEN);
            });
            line(4.0, 21.0, 13.0, 21.0);
        }
        Icon::Note => {
            draw_path(&|s| unsafe {
                s.BeginFigure(m(5.0, 4.5), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(19.0, 4.5));
                s.AddLine(m(19.0, 16.5));
                s.AddLine(m(12.0, 16.5));
                s.AddLine(m(6.5, 20.5));
                s.AddLine(m(6.5, 16.5));
                s.AddLine(m(5.0, 16.5));
                s.EndFigure(D2D1_FIGURE_END_CLOSED);
            });
            line(8.5, 9.0, 15.5, 9.0);
            line(8.5, 12.8, 13.5, 12.8);
        }
        Icon::Trash => {
            line(4.0, 7.0, 20.0, 7.0);
            draw_path(&|s| unsafe {
                s.BeginFigure(m(9.0, 7.0), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(9.0, 4.5));
                s.AddLine(m(15.0, 4.5));
                s.AddLine(m(15.0, 7.0));
                s.EndFigure(D2D1_FIGURE_END_OPEN);

                s.BeginFigure(m(6.5, 7.0), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(7.5, 20.0));
                s.AddLine(m(16.5, 20.0));
                s.AddLine(m(17.5, 7.0));
                s.EndFigure(D2D1_FIGURE_END_OPEN);
            });
            line(10.0, 10.5, 10.0, 16.5);
            line(14.0, 10.5, 14.0, 16.5);
        }
        Icon::Copy => {
            rrect(8.0, 8.0, 11.5, 12.5, 2.0);
            draw_path(&|s| unsafe {
                s.BeginFigure(m(15.5, 5.5), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(15.5, 4.0));
                s.AddLine(m(4.5, 4.0));
                s.AddLine(m(4.5, 16.5));
                s.AddLine(m(6.0, 16.5));
                s.EndFigure(D2D1_FIGURE_END_OPEN);
            });
        }
        Icon::Minus => {
            line(6.0, 12.0, 18.0, 12.0);
        }
        Icon::Plus => {
            line(12.0, 6.0, 12.0, 18.0);
            line(6.0, 12.0, 18.0, 12.0);
        }
        Icon::Close => {
            line(7.0, 7.0, 17.0, 17.0);
            line(17.0, 7.0, 7.0, 17.0);
        }
        Icon::WinMin => {
            line(7.0, 12.5, 17.0, 12.5);
        }
        Icon::WinMax => {
            rrect(7.0, 7.0, 10.0, 10.0, 2.5);
        }
        Icon::WinRestore => {
            rrect(6.5, 9.0, 8.5, 8.5, 2.2);
            draw_path(&|s| unsafe {
                s.BeginFigure(m(9.5, 6.5), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(15.5, 6.5));
                s.AddArc(&D2D1_ARC_SEGMENT {
                    point: m(18.0, 9.0),
                    size: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_F {
                        width: 2.5 * scale,
                        height: 2.5 * scale,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                s.AddLine(m(18.0, 15.0));
                s.EndFigure(D2D1_FIGURE_END_OPEN);
            });
        }
        Icon::Check => {
            draw_path(&|s| unsafe {
                s.BeginFigure(m(5.0, 12.5), D2D1_FIGURE_BEGIN_HOLLOW);
                s.AddLine(m(10.0, 17.2));
                s.AddLine(m(19.0, 7.2));
                s.EndFigure(D2D1_FIGURE_END_OPEN);
            });
        }
    }
}
