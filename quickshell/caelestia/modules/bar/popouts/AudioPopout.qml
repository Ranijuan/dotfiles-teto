pragma ComponentBehavior: Bound

import Quickshell.Io
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import Quickshell.Services.Pipewire
import Caelestia.Config
import Caelestia.I18n
import qs.components
import qs.components.controls
import qs.services

Item {
    id: root

    required property PopoutState popouts

    implicitWidth: Tokens.sizes.bar.audioWidth
    implicitHeight: layout.implicitHeight + Tokens.padding.medium * 2

    ButtonGroup {
        id: sinks
    }

    ButtonGroup {
        id: sources
    }
        ButtonGroup {
        id: puertos
    }

    property string puerto: ""
    property bool audifonosConectados: false

    Process {
        id: leerPuerto
        command: ["bash", "-c", "pactl list sinks | grep -E 'analog-output-headphones|Active Port'"]
        stdout: StdioCollector {
            onStreamFinished: {
                let activo = "speaker";
                let conectado = false;
                for (const l of text.split("
")) {
                    if (l.indexOf("Active Port") >= 0)
                        activo = l.indexOf("headphones") >= 0 ? "headphones" : "speaker";
                    else if (l.indexOf("analog-output-headphones") >= 0)
                        conectado = l.indexOf("not available") < 0;
                }
                root.puerto = activo;
                root.audifonosConectados = conectado;
            }
        }
    }

    Process {
        id: cambiarPuerto
        property string destino: "analog-output-speaker"
        command: ["bash", "-c", "pactl set-sink-port alsa_output.pci-0000_03_00.6.analog-stereo " + destino + "; pactl set-default-sink alsa_output.pci-0000_03_00.6.analog-stereo"]
        onExited: leerPuerto.running = true
    }

    Timer {
        interval: 1000
        running: true
        repeat: true
        triggeredOnStart: true
        onTriggered: leerPuerto.running = true
    }

    ColumnLayout {
        id: layout

        anchors.left: parent.left
        anchors.right: parent.right
        anchors.verticalCenter: parent.verticalCenter
        spacing: Tokens.spacing.medium

        StyledText {
            text: Tr.trCtx("Output device", "audio output device")
            font: Tokens.font.body.builders.medium.weight(Font.Medium).build()
        }

        Repeater {
            model: Audio.sinks

            StyledRadioButton {
                id: control

                required property PwNode modelData

                Layout.fillWidth: true
                ButtonGroup.group: sinks
                checked: Audio.sink?.id === modelData.id
                onClicked: Audio.setAudioSink(modelData)
                text: modelData.description
            }
        }

        StyledText {
            Layout.topMargin: Tokens.spacing.medium
            visible: root.audifonosConectados
            text: "Puerto de salida"
            font: Tokens.font.body.builders.medium.weight(Font.Medium).build()
        }

        StyledRadioButton {
            Layout.fillWidth: true
            ButtonGroup.group: puertos
            checked: root.puerto === "headphones"
            visible: root.audifonosConectados
            text: "Audífonos"
            onClicked: {
                cambiarPuerto.destino = "analog-output-headphones";
                cambiarPuerto.running = true;
            }
        }

        StyledRadioButton {
            Layout.fillWidth: true
            ButtonGroup.group: puertos
            checked: root.puerto === "speaker"
            visible: root.audifonosConectados
            text: "Parlantes laptop"
            onClicked: {
                cambiarPuerto.destino = "analog-output-speaker";
                cambiarPuerto.running = true;
            }
        }

        StyledText {
            Layout.topMargin: Tokens.spacing.medium
            text: Tr.trCtx("Input device", "audio input device")
            font: Tokens.font.body.builders.medium.weight(Font.Medium).build()
        }

        Repeater {
            model: Audio.sources

            StyledRadioButton {
                required property PwNode modelData

                Layout.fillWidth: true
                ButtonGroup.group: sources
                checked: Audio.source?.id === modelData.id
                onClicked: Audio.setAudioSource(modelData)
                text: modelData.description
            }
        }

        StyledText {
            Layout.topMargin: Tokens.spacing.medium
            text: Audio.muted ? Tr.tr("Volume (muted)") : Tr.tr("Volume (%1%)").arg(Math.round(Audio.volume * 100))
            font: Tokens.font.body.builders.medium.weight(Font.Medium).build()
        }

        CustomMouseArea {
            Layout.fillWidth: true
            implicitHeight: Tokens.padding.medium * 3

            onWheel: event => {
                if (event.angleDelta.y > 0)
                    Audio.incrementVolume();
                else if (event.angleDelta.y < 0)
                    Audio.decrementVolume();
            }

            StyledSlider {
                anchors.left: parent.left
                anchors.right: parent.right
                implicitHeight: parent.implicitHeight

                value: Audio.volume
                onInteraction: value => Audio.setVolume(value)
            }
        }

        IconTextButton {
            Layout.fillWidth: true
            Layout.topMargin: Tokens.spacing.medium
            inactiveColour: Colours.palette.m3primaryContainer
            inactiveOnColour: Colours.palette.m3onPrimaryContainer
            verticalPadding: Tokens.padding.extraSmall
            text: Tr.tr("Open settings")
            icon: "settings"

            onClicked: root.popouts.detachRequested("audio")
        }
    }
}
