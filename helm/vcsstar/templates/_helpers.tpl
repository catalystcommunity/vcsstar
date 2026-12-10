{{- define "vcsstar.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" }}
{{- end }}

{{- define "vcsstar.fullname" -}}
{{- if .Values.fullnameOverride }}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- $name := default .Chart.Name .Values.nameOverride }}
{{- if contains $name .Release.Name }}
{{- .Release.Name | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" }}
{{- end }}
{{- end }}
{{- end }}

{{- define "vcsstar.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" }}
{{ include "vcsstar.selectorLabels" . }}
app.kubernetes.io/version: {{ .Values.image.tag | default .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end }}

{{- define "vcsstar.selectorLabels" -}}
app.kubernetes.io/name: {{ include "vcsstar.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{/* Secret with the database user's `username` and `password` keys. */}}
{{- define "vcsstar.pgSecret" -}}
{{- if eq .Values.postgresql.operator "cnpg" -}}
{{ include "vcsstar.fullname" . }}-postgres-app
{{- else -}}
{{ .Values.postgresql.user }}.{{ include "vcsstar.fullname" . }}-postgres.credentials.postgresql.acid.zalan.do
{{- end -}}
{{- end }}

{{/* Service that reaches the primary. */}}
{{- define "vcsstar.pgHost" -}}
{{- if eq .Values.postgresql.operator "cnpg" -}}
{{ include "vcsstar.fullname" . }}-postgres-rw
{{- else -}}
{{ include "vcsstar.fullname" . }}-postgres
{{- end -}}
{{- end }}

{{/*
A Gateway API duration from a number of seconds or a duration string.
Gateway API accepts at most five digits for each unit, so seconds (a
number, or "Ns") are written as hours, minutes, and seconds: 100000 gives
"27h46m40s". Other strings must already be in the Gateway API form.
*/}}
{{- define "vcsstar.duration" -}}
{{- $v := . -}}
{{- if and (kindIs "string" $v) (regexMatch "^[0-9]+s$" $v) -}}
{{- $v = trimSuffix "s" $v | int64 -}}
{{- end -}}
{{- if kindIs "string" $v -}}
{{- if not (regexMatch "^([0-9]{1,5}(h|m|s|ms)){1,4}$" $v) -}}
{{- fail (printf "timeout %q is not a Gateway API duration (example: 2h30m)" $v) -}}
{{- end -}}
{{- $v -}}
{{- else -}}
{{- $s := int64 $v -}}
{{- if lt $s 0 -}}{{- fail "a timeout must not be negative" -}}{{- end -}}
{{- $h := div $s 3600 -}}{{- $m := div (mod $s 3600) 60 -}}{{- $r := mod $s 60 -}}
{{- if gt $h 99999 -}}{{- fail "a timeout must be at most 99999h" -}}{{- end -}}
{{- if eq $s 0 -}}0s
{{- else -}}
{{- if gt $h 0 }}{{ $h }}h{{ end -}}
{{- if gt $m 0 }}{{ $m }}m{{ end -}}
{{- if gt $r 0 }}{{ $r }}s{{ end -}}
{{- end -}}
{{- end -}}
{{- end }}
